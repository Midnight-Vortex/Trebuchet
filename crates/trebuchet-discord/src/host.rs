//! Trebuchet without the window for one edition, the loop of `boulder bot` (port of `Boulder/BotHost.cs` and the tick of
//! `LauncherTickLoop.cs`): it takes the lock of the window (one controller of the servers), checks the settings and the
//! token before anything touches the servers, attaches the running servers, ticks the launcher every 2 s with a watchdog,
//! and runs the bot until it is told to stop. A bot that lost Discord is started again with a backoff from 30 s up to
//! 5 min; a bot that is down for good is mentioned every 10 minutes. At the end the bot logs out and the servers keep
//! running. Exit codes: 0 stopped, 1 already running, 2 invalid settings, 3 no token, 4 token in use, 5 start failed.

use crate::config::{ConfigError, DiscordBotConfig};
use crate::connection::{DiscordBotProblem, DiscordBotState};
use crate::input_rules::sanitize_for_log;
use crate::policy::{BotConfigIssue, BotConfigIssueKind, BotPolicy};
use crate::secrets::{BotLockGuard, BotTokenStore, EnvironmentSource, TOKEN_ENVIRONMENT_VARIABLE};
use crate::service::DiscordBotService;
use crate::token::redactor;
use async_trait::async_trait;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;

/// The named mutex the window takes: the window or this host, never both (`InstallationMutexName`).
pub const INSTALLATION_MUTEX_NAME: &str = "TotTrebuchet";

/// Exit codes of `boulder bot` (port of `BotHostExitCode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotHostExitCode {
    /// Ended by Ctrl+C or a stop signal.
    Stopped = 0,
    /// The window or another `boulder bot` already controls the servers.
    AlreadyRunning = 1,
    /// No settings, settings that can not be read, or settings that are not valid.
    InvalidSettings = 2,
    /// No token in the protected file or the environment variable.
    NoToken = 3,
    /// Another Trebuchet already runs a bot with this token.
    TokenInUse = 4,
    /// Discord refused the token, the bot is not on the server, or the start failed.
    StartFailed = 5,
}

/// Where the token is (port of `BotHostTokenCheck`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotHostTokenCheck {
    /// A token was found.
    Found,
    /// None anywhere.
    Missing,
    /// The environment variable is set but holds no bot token.
    VariableNotAToken,
}

/// Where the token is (`BotHostCommand.CheckToken`).
pub fn check_token(store: &BotTokenStore, environment: &EnvironmentSource) -> BotHostTokenCheck {
    if store.load().is_some() {
        return BotHostTokenCheck::Found;
    }
    match environment(TOKEN_ENVIRONMENT_VARIABLE) {
        Some(value) if !value.trim().is_empty() => BotHostTokenCheck::VariableNotAToken,
        _ => BotHostTokenCheck::Missing,
    }
}

/// The settings, `None` when there is no settings file (nothing is created); a damaged file is an error and is left as
/// it is (`BotHostCommand.LoadSettingsFile`).
pub fn load_settings_file(path: &Path) -> Result<Option<DiscordBotConfig>, ConfigError> {
    if path.exists() { DiscordBotConfig::load_strict(path).map(Some) } else { Ok(None) }
}

/// What the host is made of (port of `IBotHostParts`): `boulder` uses the installation, the tests use stand-ins. The
/// launcher work (attach, tick) runs on the launcher thread of the implementation.
#[async_trait]
pub trait BotHostParts: Send + Sync {
    /// The edition.
    fn edition(&self) -> GameEdition;
    /// The lock the window takes ([`INSTALLATION_MUTEX_NAME`]). `Err` or `Ok(None)`: the window or another host has it.
    fn try_lock_installation(&self) -> Result<Option<BotLockGuard>, String>;
    /// The settings; `Ok(None)` when there are none (nothing is created).
    fn load_settings(&self) -> Result<Option<DiscordBotConfig>, String>;
    /// Where the token is.
    fn check_token(&self) -> BotHostTokenCheck;
    /// Attaches the servers that run (on the launcher thread).
    async fn attach_running_servers(&self) -> Result<(), String>;
    /// One tick of the launcher (on the launcher thread).
    async fn tick(&self) -> Result<(), String>;
    /// The bot.
    fn create_bot(&self) -> Result<Arc<dyn DiscordBotService>, String>;
    /// Ends the launcher thread: work still queued is dropped (`SerialBotDispatcher.Dispose`).
    fn end_launcher(&self) {}
}

/// The timings of the host (port of `BotHostTimings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotHostTimings {
    /// The next tick starts this long after the previous one ended (2 s).
    pub tick_interval: Duration,
    /// A tick that does not end within this is skipped until it does (2 min).
    pub tick_timeout: Duration,
    /// How long the end waits for a tick that still runs (10 s).
    pub tick_stop_wait: Duration,
    /// First wait before the bot is started again after it lost Discord (30 s), doubling up to `retry_max`.
    pub retry_first: Duration,
    /// Longest wait between two starts (5 min).
    pub retry_max: Duration,
    /// How often the state of the bot is looked at (1 s).
    pub state_poll: Duration,
    /// How often a bot that is down for good is mentioned (10 min).
    pub reminder_every: Duration,
    /// Longest wait for one step of the shutdown (1 min).
    pub stop_limit: Duration,
}

impl Default for BotHostTimings {
    fn default() -> Self {
        Self {
            tick_interval: Duration::from_secs(2),
            tick_timeout: Duration::from_secs(120),
            tick_stop_wait: Duration::from_secs(10),
            retry_first: Duration::from_secs(30),
            retry_max: Duration::from_secs(300),
            state_poll: Duration::from_secs(1),
            reminder_every: Duration::from_secs(600),
            stop_limit: Duration::from_secs(60),
        }
    }
}

/// The level of a line of the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostLogLevel {
    /// Information.
    Info,
    /// Warning.
    Warning,
    /// Error.
    Error,
}

/// Where the host writes its lines (the `ILogger` of `BotHost`). Nothing it prints holds the token or a path.
pub trait BotHostLog: Send + Sync {
    /// One line.
    fn log(&self, level: HostLogLevel, line: &str);
}

/// The log of the application (tracing).
#[derive(Debug, Default, Clone, Copy)]
pub struct TracingHostLog;

impl BotHostLog for TracingHostLog {
    fn log(&self, level: HostLogLevel, line: &str) {
        match level {
            HostLogLevel::Info => tracing::info!("{line}"),
            HostLogLevel::Warning => tracing::warn!("{line}"),
            HostLogLevel::Error => tracing::error!("{line}"),
        }
    }
}

/// The headless host (port of `BotHost`).
pub struct BotHost {
    parts: Arc<dyn BotHostParts>,
    log: Arc<dyn BotHostLog>,
    timings: BotHostTimings,
    shown: Arc<Mutex<Option<(DiscordBotState, DiscordBotProblem)>>>,
}

impl BotHost {
    /// A host of `parts`, writing to `log`.
    pub fn new(parts: Arc<dyn BotHostParts>, log: Arc<dyn BotHostLog>, timings: BotHostTimings) -> Self {
        Self { parts, log, timings, shown: Arc::new(Mutex::new(None)) }
    }

    fn info(&self, line: &str) {
        self.log.log(HostLogLevel::Info, line);
    }

    fn warn(&self, line: &str) {
        self.log.log(HostLogLevel::Warning, line);
    }

    fn error(&self, line: &str) {
        self.log.log(HostLogLevel::Error, line);
    }

    /// Runs until `stop` (`RunAsync`); returns the exit code.
    pub async fn run(&self, stop: CancellationToken) -> i32 {
        // Fail closed: without the lock this is not the one controller of the servers.
        let Some(_installation) = self.parts.try_lock_installation().ok().flatten() else {
            self.error(
                "Trebuchet already runs on this computer (the window or another \"boulder bot\"). Only one of them may control the servers: close it first.",
            );
            return BotHostExitCode::AlreadyRunning as i32;
        };
        // Before anything touches the servers.
        if let Some(problem) = self.check_settings() {
            return problem as i32;
        }
        if let Some(problem) = self.check_token() {
            return problem as i32;
        }
        if stop.is_cancelled() {
            return BotHostExitCode::Stopped as i32;
        }
        let edition = self.parts.edition().display_name();
        self.info(&format!(
            "Trebuchet {edition} runs without the window: server automation and Discord bot. Ctrl+C ends it, the servers keep running."
        ));

        let ticks_stop = stop.child_token();
        self.attach(&stop).await;
        let ticking = tokio::spawn(tick_loop(self.parts.clone(), self.log.clone(), self.timings, ticks_stop.clone()));
        let mut bot = None;
        let mut watcher = None;
        let exit = match self.parts.create_bot() {
            Err(error) => {
                self.error(&format!("The Discord bot could not be created: {}", redactor::redact(Some(&error))));
                BotHostExitCode::StartFailed
            }
            Ok(created) => {
                watcher = Some(self.watch_state(created.clone()));
                created.start(&stop).await;
                bot = Some(created.clone());
                match self.exit_after_start(created.as_ref(), &stop) {
                    Some(exit) => exit,
                    None => self.keep_running(created.as_ref(), &stop).await,
                }
            }
        };
        self.shutdown(bot, watcher, ticks_stop, ticking).await;
        self.info(&format!("Trebuchet {edition} without the window ended. The servers keep running."));
        exit as i32
    }

    fn check_settings(&self) -> Option<BotHostExitCode> {
        let config = match self.parts.load_settings() {
            Err(_) => {
                self.error(
                    "The settings of the Discord bot could not be read. Open them in the Trebuchet window (menu \"Discord Bot\") and save them again.",
                );
                return Some(BotHostExitCode::InvalidSettings);
            }
            Ok(None) => {
                self.error(&format!(
                    "The Discord bot of {} is not set up. Set it up in the Trebuchet window (menu \"Discord Bot\") and close the window, or check the edition flags (--live, --enhanced, --ptc).",
                    self.parts.edition().display_name()
                ));
                return Some(BotHostExitCode::InvalidSettings);
            }
            Ok(Some(config)) => config,
        };
        let policy = BotPolicy::create(Some(&config));
        if policy.is_valid() {
            return None;
        }
        self.error("The settings of the Discord bot are not valid, it does not start:");
        self.log_issues(&policy.issues);
        Some(BotHostExitCode::InvalidSettings)
    }

    fn log_issues(&self, issues: &[BotConfigIssue]) {
        let mut seen: Vec<String> = Vec::new();
        for issue in issues {
            let line = describe_issue(issue);
            if !seen.contains(&line) {
                self.error(&format!("  - {line}"));
                seen.push(line);
            }
        }
    }

    fn check_token(&self) -> Option<BotHostExitCode> {
        match self.parts.check_token() {
            BotHostTokenCheck::Found => None,
            BotHostTokenCheck::VariableNotAToken => {
                self.error(&format!(
                    "The environment variable {TOKEN_ENVIRONMENT_VARIABLE} is set but holds no bot token."
                ));
                Some(BotHostExitCode::NoToken)
            }
            BotHostTokenCheck::Missing => {
                if cfg!(windows) {
                    self.error(&format!(
                        "No bot token. Store it in the Trebuchet window (menu \"Discord Bot\") or set the environment variable {TOKEN_ENVIRONMENT_VARIABLE}."
                    ));
                } else {
                    self.error(&format!(
                        "No bot token. Set the environment variable {TOKEN_ENVIRONMENT_VARIABLE} (the only way without Windows)."
                    ));
                }
                Some(BotHostExitCode::NoToken)
            }
        }
    }

    async fn attach(&self, stop: &CancellationToken) {
        let parts = self.parts.clone();
        let mut attach = tokio::spawn(async move { parts.attach_running_servers().await });
        tokio::select! {
            result = &mut attach => match result {
                Ok(Ok(())) => {}
                // The tick looks for the running servers again before it starts any.
                Ok(Err(error)) => self.error(&format!("Attaching the running servers failed: {}", redactor::redact(Some(&error)))),
                Err(error) => self.error(&format!("Attaching the running servers failed: {error}")),
            },
            () = tokio::time::sleep(self.timings.tick_timeout) => {
                self.error(&format!(
                    "Attaching the running servers did not complete within {:?}, the tick waits for it",
                    self.timings.tick_timeout
                ));
            }
            () = stop.cancelled() => {}
        }
    }

    fn watch_state(&self, bot: Arc<dyn DiscordBotService>) -> JoinHandle<()> {
        let mut changes = bot.watch_status();
        let log = self.log.clone();
        let shown = self.shown.clone();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let status = changes.borrow_and_update().clone();
                show_state(
                    log.as_ref(),
                    &shown,
                    status.state,
                    status.problem,
                    status.guild_name.as_deref(),
                    status.bot_name.as_deref(),
                );
            }
        })
    }

    /// The first start decides: a problem that only the settings or the user can fix ends the host (`ExitAfterStart`).
    fn exit_after_start(&self, bot: &dyn DiscordBotService, stop: &CancellationToken) -> Option<BotHostExitCode> {
        if stop.is_cancelled() {
            return Some(BotHostExitCode::Stopped);
        }
        let status = bot.status();
        // Connected, or still connecting (a later ready connects); Discord not reachable yet: started again later.
        if matches!(status.state, DiscordBotState::Starting | DiscordBotState::Connected)
            || (status.state == DiscordBotState::Error && status.problem == DiscordBotProblem::ConnectionLost)
        {
            return None;
        }
        let exit = if status.state != DiscordBotState::Error {
            BotHostExitCode::StartFailed
        } else {
            match status.problem {
                DiscordBotProblem::InvalidSettings => BotHostExitCode::InvalidSettings,
                DiscordBotProblem::NoToken => BotHostExitCode::NoToken,
                DiscordBotProblem::TokenInUse => BotHostExitCode::TokenInUse,
                _ => BotHostExitCode::StartFailed,
            }
        };
        show_state(self.log.as_ref(), &self.shown, status.state, status.problem, None, None);
        if status.problem == DiscordBotProblem::InvalidSettings {
            self.log_issues(&status.issues);
        }
        self.error("The Discord bot did not start, \"boulder bot\" ends.");
        Some(exit)
    }

    /// Until the stop. A bot that lost Discord is started again, waiting longer each time (`KeepRunningAsync`).
    async fn keep_running(&self, bot: &dyn DiscordBotService, stop: &CancellationToken) -> BotHostExitCode {
        let mut delay = self.timings.retry_first;
        let mut retry_at: Option<Instant> = None;
        let mut last_reminder = Instant::now();
        loop {
            tokio::select! {
                () = tokio::time::sleep(self.timings.state_poll) => {}
                () = stop.cancelled() => return BotHostExitCode::Stopped,
            }
            let status = bot.status();
            // GuildNotFound after a start that worked: Discord reported the server as not there (an outage, the bot was
            // removed and invited again). Nothing else ends this, the host would run on without a bot for ever.
            if status.state == DiscordBotState::Error
                && matches!(
                    status.problem,
                    DiscordBotProblem::ConnectionLost | DiscordBotProblem::GuildNotFound | DiscordBotProblem::Unknown
                )
            {
                let now = Instant::now();
                let at = *retry_at.get_or_insert(now + delay);
                if now < at {
                    continue;
                }
                self.info("Discord bot: connecting again");
                bot.start(stop).await;
                delay = (delay * 2).min(self.timings.retry_max);
                retry_at = None;
            } else {
                retry_at = None;
                if status.state == DiscordBotState::Connected {
                    delay = self.timings.retry_first;
                } else if status.state == DiscordBotState::Error
                    && last_reminder.elapsed() >= self.timings.reminder_every
                {
                    // A problem that does not heal by itself: the launcher keeps managing the servers, but this must not stay
                    // unnoticed in a log nobody reads.
                    last_reminder = Instant::now();
                    self.warn(&format!(
                        "The Discord bot is not running ({}). The servers are still managed. Fix it in the Trebuchet window or end \"boulder bot\" and start it again.",
                        status.problem
                    ));
                }
            }
        }
    }

    /// The bot logs out, the tick ends, launcher work still queued is dropped. The servers keep running.
    async fn shutdown(
        &self,
        bot: Option<Arc<dyn DiscordBotService>>,
        watcher: Option<JoinHandle<()>>,
        ticks_stop: CancellationToken,
        ticking: JoinHandle<()>,
    ) {
        if let Some(bot) = bot {
            if tokio::time::timeout(self.timings.stop_limit, bot.stop()).await.is_err() {
                self.warn("stopping the Discord bot failed: no end in time");
            }
            if tokio::time::timeout(self.timings.stop_limit, bot.dispose()).await.is_err() {
                self.warn("disposing the Discord bot failed: no end in time");
            }
        }
        if let Some(watcher) = watcher {
            watcher.abort();
        }
        ticks_stop.cancel();
        if tokio::time::timeout(self.timings.stop_limit, ticking).await.is_err() {
            self.warn("ending the launcher tick failed: no end in time");
        }
        self.parts.end_launcher();
    }
}

/// Prints a change of state (not of the latency). Names come cleaned from the bot, never the token (`ShowState`).
fn show_state(
    log: &dyn BotHostLog,
    shown: &Mutex<Option<(DiscordBotState, DiscordBotProblem)>>,
    state: DiscordBotState,
    problem: DiscordBotProblem,
    guild: Option<&str>,
    bot_name: Option<&str>,
) {
    if let Ok(mut last) = shown.lock() {
        if *last == Some((state, problem)) {
            return;
        }
        *last = Some((state, problem));
    }
    match state {
        DiscordBotState::Connected if problem == DiscordBotProblem::InvalidSettings => {
            log.log(HostLogLevel::Warning, "Discord bot: connected, but the settings are not valid: it allows nothing")
        }
        DiscordBotState::Connected => log.log(
            HostLogLevel::Info,
            &format!(
                "Discord bot: connected to {} as {}",
                sanitize_for_log(Some(guild.unwrap_or("-"))),
                sanitize_for_log(Some(bot_name.unwrap_or("-")))
            ),
        ),
        DiscordBotState::Error => log.log(HostLogLevel::Error, &format!("Discord bot: {}", describe_problem(problem))),
        _ => log.log(HostLogLevel::Info, &format!("Discord bot: {}", state.to_string().to_lowercase())),
    }
}

/// What is wrong with the settings, in one line (`Describe(BotConfigIssue)`). Never the token.
pub fn describe_issue(issue: &BotConfigIssue) -> String {
    let detail = sanitize_for_log(Some(&redactor::redact(Some(&issue.detail))));
    match issue.kind {
        BotConfigIssueKind::GuildMissing => "the server ID (guild) is missing".into(),
        BotConfigIssueKind::SuperAdminMissing => "the user ID of the super admin is missing".into(),
        BotConfigIssueKind::NoRoles => {
            "no role is allowed: at least one role ID is needed (user ID and role are both required)".into()
        }
        BotConfigIssueKind::EveryoneRole => "the role @everyone is not allowed".into(),
        BotConfigIssueKind::InvalidId => format!("not a Discord ID (17 to 20 digits): {detail}"),
        BotConfigIssueKind::InvalidLimit => format!("a limit is out of range: {detail}"),
        BotConfigIssueKind::InvalidPostponeChoices => format!("the postpone choices are not valid: {detail}"),
        BotConfigIssueKind::UnknownCommand => format!("unknown command: {detail}"),
        kind => format!("{kind} {detail}"),
    }
}

/// What is wrong with the bot, in words for the console (`Describe(DiscordBotProblem)`).
pub fn describe_problem(problem: DiscordBotProblem) -> &'static str {
    match problem {
        DiscordBotProblem::NoToken => "no token",
        DiscordBotProblem::InvalidSettings => "the settings are not valid",
        DiscordBotProblem::TokenInUse => {
            "another Trebuchet already runs a bot with this token (the window or \"boulder bot\" of another edition)"
        }
        DiscordBotProblem::LoginFailed => {
            "Discord refused the token (reset it in the developer portal and store the new one)"
        }
        DiscordBotProblem::GuildNotFound => {
            "the bot is not on the configured Discord server (invite it, check the server ID)"
        }
        DiscordBotProblem::ConnectionLost => "no connection to Discord, trying again",
        _ => "the start failed",
    }
}

/// The launcher tick of a host without a window (port of `LauncherTickLoop`): the next tick starts an interval after the
/// previous one ended; a failing tick is logged and the next one runs; a tick that does not end within the timeout is
/// logged and no new tick starts until it ended (never two at once). Ends when `token` is cancelled.
pub async fn tick_loop(
    parts: Arc<dyn BotHostParts>,
    log: Arc<dyn BotHostLog>,
    timings: BotHostTimings,
    token: CancellationToken,
) {
    let mut running: Option<JoinHandle<Result<(), String>>> = None;
    let mut hung = false;
    let mut failures_in_a_row = 0u32;
    while !token.is_cancelled() {
        let still_running = running.as_ref().is_some_and(|r| !r.is_finished());
        if !still_running {
            if hung {
                hung = false;
                log.log(HostLogLevel::Warning, "Launcher tick completed late, ticking again");
            }
            let tick_parts = parts.clone();
            let mut tick = tokio::spawn(async move { tick_parts.tick().await });
            let ended = tokio::select! {
                result = &mut tick => Some(result),
                () = tokio::time::sleep(timings.tick_timeout) => None,
                () = token.cancelled() => None,
            };
            match ended {
                Some(result) => {
                    let failure = match result {
                        Ok(Ok(())) => None,
                        Ok(Err(error)) => Some(error),
                        Err(error) if error.is_cancelled() => None,
                        Err(error) => Some(error.to_string()),
                    };
                    match failure {
                        None => failures_in_a_row = 0,
                        Some(error) => {
                            failures_in_a_row += 1;
                            log.log(
                                HostLogLevel::Error,
                                &format!(
                                    "Launcher tick failed ({failures_in_a_row} in a row): {}",
                                    redactor::redact(Some(&error))
                                ),
                            );
                        }
                    }
                    running = None;
                }
                None => {
                    if !token.is_cancelled() {
                        hung = true;
                        log.log(
                            HostLogLevel::Error,
                            &format!(
                                "Launcher tick did not complete within {:?}, it is skipped until it does",
                                timings.tick_timeout
                            ),
                        );
                    }
                    running = Some(tick);
                }
            }
        }
        tokio::select! {
            () = tokio::time::sleep(timings.tick_interval) => {}
            () = token.cancelled() => break,
        }
    }
    // A tick that runs right now may end before the host goes on with its shutdown; a hung one is not waited for.
    if let Some(tick) = running
        && !hung
    {
        let _ = tokio::time::timeout(timings.tick_stop_wait, tick).await;
    }
}
