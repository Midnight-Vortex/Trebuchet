//! The sequence runner and the execution of every action (port of `Sequences/SequenceRunner.cs`, `SequenceArgs.cs`,
//! the `Execute` methods of the ten `SequenceAction*` classes and the internal `SequenceActionRestartCountdown`).
//!
//! The model of the actions is `trebuchet_data::sequence`; what an action needs of the launcher is the
//! [`SequenceHost`].

use crate::clock::{span, to_std};
use crate::schedule::Warning;
use crate::scripts::{ProgramError, ProgramSpec, execute_program};
use crate::state::{ProcessState, SequenceProgress};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use trebuchet_data::sequence::{
    BackupServerAction, BroadcastAction, DiscordWebhookAction, ExecuteProcessAction, RConCommandAction,
    RestRequestAction, SequenceAction, WaitAction, WaitOfflineAction, WaitOnlineAction, parse_rest_headers,
};
use trebuchet_net::{RestMethod, RestRequest, WebhookError};

/// Poll interval of `WaitOnline` and `WaitOffline` (500 ms).
pub const WAIT_POLL: Duration = Duration::from_millis(500);
/// Longest single wait of `Wait` and of the countdown (1 s).
const WAIT_STEP: Duration = Duration::from_secs(1);

/// What ends a sequence early.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SequenceError {
    /// `OperationCanceledException`: the sequence was cancelled, or an action with `CancelOnFailure` failed.
    #[error("{0}")]
    Cancelled(String),
    /// Any other error (the main action failed).
    #[error("{0}")]
    Failed(String),
}

impl SequenceError {
    fn cancelled() -> Self {
        Self::Cancelled("The operation was canceled.".to_string())
    }
}

/// What the main action of a sequence does (the `MainAction` delegate of `SequenceArgs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainAction {
    /// `CatapultServer(instance)`.
    Start,
    /// `CloseServer(instance)`.
    Close,
    /// `RestartServerAsync(instance)`.
    Restart,
    /// `StopServerNow(instance, reason)`: the stop of a timed stop countdown.
    StopNow(String),
}

/// The built-in countdown of the DSL (`SequenceActionRestartCountdown`): each warning at its time before the end,
/// ending early when nobody is connected (optional) or the server no longer runs. Only in generated sequences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartCountdown {
    pub warnings: Vec<Warning>,
    pub early_when_empty: bool,
}

impl RestartCountdown {
    /// How long it runs when the server does not empty before (its first warning, `Length`).
    pub fn length(&self) -> TimeDelta {
        self.warnings.iter().map(|w| w.before).filter(|&b| b > TimeDelta::zero()).max().unwrap_or_default()
    }
}

/// An action as the runner executes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunAction {
    /// An action of a saved sequence.
    Saved(SequenceAction),
    /// The built-in countdown.
    Countdown(RestartCountdown),
}

impl RunAction {
    pub fn is_main_action(&self) -> bool {
        matches!(self, Self::Saved(SequenceAction::MainAction(_)))
    }
}

/// The server of an instance as the actions see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerView {
    pub state: ProcessState,
    pub online: bool,
    pub players: i32,
    pub has_rcon: bool,
}

/// What the actions need of the launcher (`SequenceArgs.Launcher`, `BackupManager`, the webhook and REST clients).
#[async_trait(?Send)]
pub trait SequenceHost {
    /// The clock of the launcher.
    fn now_utc(&self) -> DateTime<Utc>;
    /// The server process of the instance (a stopped one stays listed while its sequence runs).
    fn server(&self, instance: i32) -> Option<ServerView>;
    /// Sends an RCon command to the server of the instance (connect or authentication errors are `Err`).
    async fn rcon(&self, instance: i32, command: &str) -> Result<(), String>;
    /// `Launcher.BroadcastMessage`: true when the message went out over RCon or Discord.
    async fn broadcast(&self, instance: i32, message: &str, reason: &str, rcon: bool, discord: bool) -> bool;
    /// `BackupManager.PerformServerBackup(instance, maxAge)`.
    async fn backup_server(&self, instance: i32, max_age: TimeDelta, cancel: CancellationToken) -> Result<(), String>;
    /// Runs the main action.
    async fn main_action(&self, instance: i32, action: &MainAction) -> Result<(), String>;
    /// One message to one webhook (`SequenceActionDiscordWebHook`, at most 30 s).
    async fn webhook(&self, url: &str, message: &str) -> Result<(), WebhookError>;
    /// A REST request.
    async fn rest(&self, request: &RestRequest) -> Result<u16, String>;
    /// `SequenceArgs.Expand`: the macros of the instance, then `{Reason}`.
    fn expand(&self, instance: i32, reason: &str, text: &str) -> String;
    /// `IProgress<SequenceProgress>.Report`.
    fn report(&self, progress: SequenceProgress);
}

/// The arguments of a run (`SequenceArgs`).
#[derive(Debug, Clone)]
pub struct SequenceArgs {
    pub instance: i32,
    pub reason: String,
    pub cancel: CancellationToken,
    pub main_action: MainAction,
}

/// `SequenceRunner.ExecuteSequence`: runs the actions in order and reports `(instance, done, count)` before, after
/// each action, and `(0, 0)` at the end. Cancellation is checked before every action.
pub async fn execute_sequence(
    host: &dyn SequenceHost,
    actions: &[RunAction],
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let count = actions.len();
    host.report(SequenceProgress::new(args.instance, 0, count));
    for (index, action) in actions.iter().enumerate() {
        if args.cancel.is_cancelled() {
            return Err(SequenceError::cancelled());
        }
        execute_action(host, action, args).await?;
        host.report(SequenceProgress::new(args.instance, index + 1, count));
    }
    host.report(SequenceProgress::new(args.instance, 0, 0));
    Ok(())
}

async fn execute_action(host: &dyn SequenceHost, action: &RunAction, args: &SequenceArgs) -> Result<(), SequenceError> {
    match action {
        RunAction::Countdown(countdown) => run_countdown(host, countdown, args).await,
        RunAction::Saved(action) => match action {
            SequenceAction::MainAction(_) => {
                host.main_action(args.instance, &args.main_action).await.map_err(SequenceError::Failed)
            }
            SequenceAction::Wait(action) => run_wait(host, action, args).await,
            SequenceAction::WaitOnline(action) => run_wait_online(host, action, args).await,
            SequenceAction::WaitOffline(action) => run_wait_offline(host, action, args).await,
            SequenceAction::Broadcast(action) => run_broadcast(host, action, args).await,
            SequenceAction::RConCommand(action) => run_rcon(host, action, args).await,
            SequenceAction::DiscordWebhook(action) => run_webhook(host, action, args).await,
            SequenceAction::ExecuteProcess(action) => run_process(host, action, args).await,
            SequenceAction::RestRequest(action) => run_rest(host, action, args).await,
            SequenceAction::BackupServer(action) => run_backup(host, action, args).await,
        },
    }
}

/// A failure of an action: with `CancelOnFailure` it ends the sequence, otherwise it is only logged.
fn fail(cancel_on_failure: bool, message: &str, detail: Option<&str>) -> Result<(), SequenceError> {
    if cancel_on_failure {
        return Err(SequenceError::Cancelled(message.to_string()));
    }
    match detail {
        Some(detail) => error!("{message}: {detail}"),
        None => error!("{message}"),
    }
    Ok(())
}

/// Sleeps, or fails with cancelled when the sequence is cancelled first (`Task.Delay(..., token)`).
async fn sleep(duration: Duration, cancel: &CancellationToken) -> Result<(), SequenceError> {
    tokio::select! {
        () = cancel.cancelled() => Err(SequenceError::cancelled()),
        () = tokio::time::sleep(duration) => Ok(()),
    }
}

/// Offline means the process ended (`SequenceActionWaitOffline.IsServerRunning`).
fn is_server_running(host: &dyn SequenceHost, instance: i32) -> bool {
    host.server(instance).is_some_and(|s| s.state.is_running())
}

/// `SequenceActionWait`: waits; ends early when the server is online with nobody connected (`SkipIfNoPlayers`; the
/// player count is only trusted while the query answers).
async fn run_wait(host: &dyn SequenceHost, action: &WaitAction, args: &SequenceArgs) -> Result<(), SequenceError> {
    let end = host.now_utc() + span(action.wait_time);
    while host.now_utc() < end {
        if args.cancel.is_cancelled() {
            return Err(SequenceError::cancelled());
        }
        if action.skip_if_no_players && host.server(args.instance).is_some_and(|s| s.online && s.players == 0) {
            return Ok(());
        }
        let remaining = end - host.now_utc();
        if remaining <= TimeDelta::zero() {
            break;
        }
        sleep(to_std(remaining).min(WAIT_STEP), &args.cancel).await?;
    }
    Ok(())
}

/// `SequenceActionWaitOnline`: polls every 500 ms until the server is online; stops early when it died.
async fn run_wait_online(
    host: &dyn SequenceHost,
    action: &WaitOnlineAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let start = host.now_utc();
    if host.server(args.instance).is_none() {
        return fail(action.cancel_on_failure, "Server is not launched", None);
    }
    let timeout = span(action.time_out);
    loop {
        let state = host.server(args.instance).map(|s| s.state);
        let waiting = state.is_some_and(|s| s != ProcessState::Online && s.is_running());
        if !waiting || host.now_utc() - start >= timeout {
            break;
        }
        sleep(WAIT_POLL, &args.cancel).await?;
    }
    let online = host.server(args.instance).is_some_and(|s| s.state == ProcessState::Online);
    if action.cancel_on_failure && !online {
        return Err(SequenceError::Cancelled("Server failed to get online".to_string()));
    }
    Ok(())
}

/// `SequenceActionWaitOffline`: waits until the process ended.
async fn run_wait_offline(
    host: &dyn SequenceHost,
    action: &WaitOfflineAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let start = host.now_utc();
    let timeout = span(action.time_out);
    while is_server_running(host, args.instance) && host.now_utc() - start < timeout {
        sleep(WAIT_POLL, &args.cancel).await?;
    }
    if action.cancel_on_failure && is_server_running(host, args.instance) {
        return Err(SequenceError::Cancelled("Server failed to get offline".to_string()));
    }
    Ok(())
}

/// `SequenceActionBroadcast`: a message to the players over RCon and/or the Discord webhooks of the save.
async fn run_broadcast(
    host: &dyn SequenceHost,
    action: &BroadcastAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    if action.message.trim().is_empty() {
        return Ok(());
    }
    if host.broadcast(args.instance, &action.message, &args.reason, action.send_rcon, action.send_discord).await {
        return Ok(());
    }
    if action.cancel_on_failure {
        return Err(SequenceError::Cancelled("Message could not be sent (RCon/Discord unavailable)".to_string()));
    }
    warn!("Message could not be sent (RCon/Discord unavailable)");
    Ok(())
}

/// `SequenceActionRConCommand`: the expanded command over the RCon of the instance.
async fn run_rcon(
    host: &dyn SequenceHost,
    action: &RConCommandAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let Some(server) = host.server(args.instance) else {
        return fail(action.cancel_on_failure, "Server is not Running", None);
    };
    if !server.has_rcon {
        return fail(action.cancel_on_failure, "RCon is not available on this server", None);
    }
    let command = host.expand(args.instance, &args.reason, &action.rcon_command);
    let sent = tokio::select! {
        () = args.cancel.cancelled() => Err("The operation was canceled.".to_string()),
        sent = host.rcon(args.instance, &command) => sent,
    };
    match sent {
        Ok(()) => Ok(()),
        Err(detail) => fail(action.cancel_on_failure, "Failed to send RCon command", Some(&detail)),
    }
}

/// `SequenceActionDiscordWebHook`: the expanded message to one webhook (at most 30 s).
async fn run_webhook(
    host: &dyn SequenceHost,
    action: &DiscordWebhookAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    if action.message.trim().is_empty() {
        return Ok(());
    }
    if action.discord_web_hook.is_empty() {
        return fail(action.cancel_on_failure, "Webhook is empty", None);
    }
    if !trebuchet_net::webhook::is_webhook_url(&action.discord_web_hook) {
        return fail(action.cancel_on_failure, "Webhook URL is invalid", None);
    }
    let message = host.expand(args.instance, &args.reason, &action.message);
    let sent = tokio::select! {
        () = args.cancel.cancelled() => Err(WebhookError::Http("The operation was canceled.".to_string())),
        sent = host.webhook(&action.discord_web_hook, &message) => sent,
    };
    match sent {
        Ok(()) => Ok(()),
        Err(error) => fail(action.cancel_on_failure, "Failed to send webhook", Some(&error.to_string())),
    }
}

/// `SequenceActionExecuteProcess`: starts a program, optionally waits for it (at most an hour).
async fn run_process(
    host: &dyn SequenceHost,
    action: &ExecuteProcessAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let spec = ProgramSpec {
        filename: action.filename.clone(),
        arguments: host.expand(args.instance, &args.reason, &action.arguments),
        create_no_window: action.create_no_window,
        use_shell_execute: action.use_shell_execute,
    };
    let max_wait = span(ExecuteProcessAction::MAX_WAIT).to_std().unwrap_or(Duration::from_secs(3600));
    match execute_program(
        &spec,
        action.wait_for_process_to_exit,
        action.cancel_if_exit_code_is_error,
        max_wait,
        &args.cancel,
    )
    .await
    {
        Ok(()) => Ok(()),
        Err(ProgramError::Cancelled) => Err(SequenceError::cancelled()),
        Err(error) => fail(action.cancel_on_failure, &error.to_string(), None),
    }
}

/// The headers of a REST action with their values expanded, one `Name:Value` per line.
fn expanded_headers(host: &dyn SequenceHost, action: &RestRequestAction, args: &SequenceArgs) -> String {
    parse_rest_headers(&action.headers)
        .into_iter()
        .map(|(name, value)| format!("{name}:{}", host.expand(args.instance, &args.reason, &value)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `SequenceActionSendRESTQuery`: an HTTP request with the expanded body and header values.
async fn run_rest(
    host: &dyn SequenceHost,
    action: &RestRequestAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    if action.url.is_empty() {
        return fail(action.cancel_on_failure, "URL is invalid", None);
    }
    let request = RestRequest {
        url: action.url.clone(),
        method: RestMethod::from_index(action.http_method),
        body: host.expand(args.instance, &args.reason, &action.body),
        headers: expanded_headers(host, action, args),
        timeout: to_std(span(action.effective_timeout())),
    };
    let sent = tokio::select! {
        () = args.cancel.cancelled() => return Err(SequenceError::cancelled()),
        sent = host.rest(&request) => sent,
    };
    match sent {
        Ok(_) => Ok(()),
        Err(detail) => fail(action.cancel_on_failure, "Failed to send request", Some(&detail)),
    }
}

/// `SequenceActionBackupServerData`: a zip of the save; refused while the server process runs.
async fn run_backup(
    host: &dyn SequenceHost,
    action: &BackupServerAction,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    // A stopped server stays listed until its sequence ended: only a running process blocks the backup.
    if is_server_running(host, args.instance) {
        return fail(action.cancel_on_failure, "Cannot backup while server is running", None);
    }
    let result = host.backup_server(args.instance, span(action.max_age), args.cancel.clone()).await;
    if args.cancel.is_cancelled() {
        return Err(SequenceError::cancelled());
    }
    match result {
        Ok(()) => Ok(()),
        Err(detail) => {
            let message = "Failed to perform sequence backup";
            error!("{message}: {detail}");
            if action.cancel_on_failure { Err(SequenceError::Cancelled(message.into())) } else { Ok(()) }
        }
    }
}

/// The built-in countdown (`SequenceActionRestartCountdown.Execute`).
async fn run_countdown(
    host: &dyn SequenceHost,
    countdown: &RestartCountdown,
    args: &SequenceArgs,
) -> Result<(), SequenceError> {
    let mut ordered: Vec<&Warning> = countdown.warnings.iter().filter(|w| w.before > TimeDelta::zero()).collect();
    ordered.sort_by_key(|w| std::cmp::Reverse(w.before));
    let Some(first) = ordered.first() else { return Ok(()) };
    let total = first.before;
    let start = host.now_utc();
    for warning in &ordered {
        if !wait_until(host, countdown, args, start + (total - warning.before)).await? {
            return Ok(());
        }
        host.broadcast(args.instance, &warning.message, &args.reason, true, true).await;
    }
    wait_until(host, countdown, args, start + total).await?;
    Ok(())
}

/// False when the countdown can end early: the server is empty (with `early_when_empty`) or no longer runs.
async fn wait_until(
    host: &dyn SequenceHost,
    countdown: &RestartCountdown,
    args: &SequenceArgs,
    until: DateTime<Utc>,
) -> Result<bool, SequenceError> {
    loop {
        if args.cancel.is_cancelled() {
            return Err(SequenceError::cancelled());
        }
        // A server that crashed is neither cleaned up nor restarted while a sequence of it runs: a timed stop or
        // restart (up to a day) kept it down until its end. The countdown ends, the crash restart follows.
        if !is_server_running(host, args.instance) {
            info!("Server {} no longer runs, its countdown ends", args.instance);
            return Ok(false);
        }
        let empty = host.server(args.instance).is_none_or(|s| s.online && s.players == 0);
        if countdown.early_when_empty && empty {
            info!("No players are connected, initiating early restart of instance {}", args.instance);
            return Ok(false);
        }
        let remaining = until - host.now_utc();
        if remaining <= TimeDelta::zero() {
            return Ok(true);
        }
        sleep(to_std(remaining).min(WAIT_STEP), &args.cancel).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clock;
    use crate::testing::clock;
    use std::cell::RefCell;
    use std::sync::Arc;
    use trebuchet_data::TimeSpan;
    use trebuchet_data::sequence::MainAction as SavedMain;

    /// A host with one server whose state the test sets, recording everything.
    struct Host {
        clock: Arc<dyn Clock>,
        server: RefCell<Option<ServerView>>,
        log: RefCell<Vec<String>>,
        progress: RefCell<Vec<SequenceProgress>>,
        broadcast_ok: bool,
        fail_main: bool,
        cancel_backup: bool,
    }

    impl Host {
        fn new(server: Option<ServerView>) -> Self {
            Self {
                clock: clock(),
                server: RefCell::new(server),
                log: RefCell::new(Vec::new()),
                progress: RefCell::new(Vec::new()),
                broadcast_ok: true,
                fail_main: false,
                cancel_backup: false,
            }
        }

        fn log(&self) -> Vec<String> {
            self.log.borrow().clone()
        }

        fn set(&self, server: Option<ServerView>) {
            *self.server.borrow_mut() = server;
        }
    }

    fn running(online: bool, players: i32) -> Option<ServerView> {
        Some(ServerView {
            state: if online { ProcessState::Online } else { ProcessState::Running },
            online,
            players,
            has_rcon: true,
        })
    }

    #[async_trait(?Send)]
    impl SequenceHost for Host {
        fn now_utc(&self) -> DateTime<Utc> {
            self.clock.now_utc()
        }

        fn server(&self, _instance: i32) -> Option<ServerView> {
            *self.server.borrow()
        }

        async fn rcon(&self, _instance: i32, command: &str) -> Result<(), String> {
            self.log.borrow_mut().push(format!("rcon {command}"));
            Ok(())
        }

        async fn broadcast(&self, _instance: i32, message: &str, reason: &str, rcon: bool, discord: bool) -> bool {
            self.log.borrow_mut().push(format!("broadcast {message} ({reason}) {rcon} {discord}"));
            self.broadcast_ok
        }

        async fn backup_server(
            &self,
            _instance: i32,
            max_age: TimeDelta,
            cancel: CancellationToken,
        ) -> Result<(), String> {
            self.log.borrow_mut().push(format!("backup {}", max_age.num_days()));
            if self.cancel_backup {
                cancel.cancel();
                return Err("cancelled".into());
            }
            Ok(())
        }

        async fn main_action(&self, _instance: i32, action: &MainAction) -> Result<(), String> {
            self.log.borrow_mut().push(format!("main {action:?}"));
            if self.fail_main { Err("main failed".into()) } else { Ok(()) }
        }

        async fn webhook(&self, url: &str, message: &str) -> Result<(), WebhookError> {
            self.log.borrow_mut().push(format!("webhook {url} {message}"));
            Ok(())
        }

        async fn rest(&self, request: &RestRequest) -> Result<u16, String> {
            self.log.borrow_mut().push(format!(
                "rest {} {} {} {}",
                request.method.as_str(),
                request.url,
                request.body,
                request.headers
            ));
            Ok(200)
        }

        fn expand(&self, _instance: i32, reason: &str, text: &str) -> String {
            text.replace("{servername}", "Exiles").replace("{Reason}", reason)
        }

        fn report(&self, progress: SequenceProgress) {
            self.progress.borrow_mut().push(progress);
        }
    }

    fn args(main: MainAction) -> SequenceArgs {
        SequenceArgs { instance: 2, reason: "Update".into(), cancel: CancellationToken::new(), main_action: main }
    }

    fn saved(actions: Vec<SequenceAction>) -> Vec<RunAction> {
        actions.into_iter().map(RunAction::Saved).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn runs_in_order_and_reports_progress() {
        let host = Host::new(running(true, 3));
        let actions = saved(vec![
            SequenceAction::Broadcast(BroadcastAction { message: "Bye {servername}".into(), ..Default::default() }),
            SequenceAction::RConCommand(RConCommandAction {
                rcon_command: "save {Reason}".into(),
                cancel_on_failure: true,
            }),
            SequenceAction::MainAction(SavedMain {}),
        ]);
        execute_sequence(&host, &actions, &args(MainAction::Restart)).await.unwrap();
        assert_eq!(host.log(), ["broadcast Bye {servername} (Update) true true", "rcon save Update", "main Restart"]);
        let progress: Vec<(usize, usize)> = host.progress.borrow().iter().map(|p| (p.current, p.total)).collect();
        assert_eq!(progress, [(0, 3), (1, 3), (2, 3), (3, 3), (0, 0)]);
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_on_failure_ends_the_sequence() {
        let mut host = Host::new(None);
        let actions = saved(vec![
            SequenceAction::RConCommand(RConCommandAction { rcon_command: "x".into(), cancel_on_failure: false }),
            SequenceAction::WaitOnline(WaitOnlineAction { cancel_on_failure: false, ..Default::default() }),
            SequenceAction::Broadcast(BroadcastAction {
                message: "hi".into(),
                cancel_on_failure: true,
                ..Default::default()
            }),
            SequenceAction::MainAction(SavedMain {}),
        ]);
        host.broadcast_ok = false;
        let result = execute_sequence(&host, &actions, &args(MainAction::Start)).await;
        assert_eq!(
            result,
            Err(SequenceError::Cancelled("Message could not be sent (RCon/Discord unavailable)".into()))
        );
        assert!(!host.log().iter().any(|l| l.starts_with("main")), "the failure ends it before the main action");
        host.fail_main = true;
        let main = saved(vec![SequenceAction::MainAction(SavedMain {})]);
        assert_eq!(
            execute_sequence(&host, &main, &args(MainAction::Start)).await,
            Err(SequenceError::Failed("main failed".into()))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn waits_skip_and_time_out() {
        let host = Host::new(running(true, 0));
        let wait = saved(vec![SequenceAction::Wait(WaitAction {
            wait_time: TimeSpan::from_minutes(5),
            skip_if_no_players: true,
        })]);
        let start = host.now_utc();
        execute_sequence(&host, &wait, &args(MainAction::Start)).await.unwrap();
        assert_eq!(host.now_utc(), start, "an empty online server ends the wait at once");
        host.set(running(true, 1));
        execute_sequence(&host, &wait, &args(MainAction::Start)).await.unwrap();
        assert_eq!(host.now_utc() - start, TimeDelta::minutes(5));

        host.set(running(false, 0));
        let online = saved(vec![SequenceAction::WaitOnline(WaitOnlineAction {
            cancel_on_failure: true,
            time_out: TimeSpan::from_minutes(1),
        })]);
        let before = host.now_utc();
        assert_eq!(
            execute_sequence(&host, &online, &args(MainAction::Start)).await,
            Err(SequenceError::Cancelled("Server failed to get online".into()))
        );
        assert!(host.now_utc() - before >= TimeDelta::minutes(1));

        let offline = saved(vec![SequenceAction::WaitOffline(WaitOfflineAction {
            cancel_on_failure: true,
            time_out: TimeSpan::from_seconds(2),
        })]);
        assert_eq!(
            execute_sequence(&host, &offline, &args(MainAction::Start)).await,
            Err(SequenceError::Cancelled("Server failed to get offline".into()))
        );
        host.set(Some(ServerView { state: ProcessState::Stopped, online: false, players: 0, has_rcon: false }));
        execute_sequence(&host, &offline, &args(MainAction::Start)).await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_stops_a_wait() {
        let host = Host::new(running(true, 4));
        let wait = saved(vec![SequenceAction::Wait(WaitAction::default()), SequenceAction::MainAction(SavedMain {})]);
        let arguments = args(MainAction::Close);
        let cancel = arguments.cancel.clone();
        let (result, ()) = tokio::join!(execute_sequence(&host, &wait, &arguments), async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            cancel.cancel();
        });
        assert!(matches!(result, Err(SequenceError::Cancelled(_))));
        assert!(host.log().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_during_last_backup_ends_sequence_even_without_cancel_on_failure() {
        let mut host = Host::new(None);
        let arguments = args(MainAction::Start);
        host.cancel_backup = true;
        let actions = saved(vec![SequenceAction::BackupServer(BackupServerAction::default())]);
        assert_eq!(execute_sequence(&host, &actions, &arguments).await, Err(SequenceError::cancelled()));
        assert_eq!(host.log(), ["backup 7"]);
    }

    #[tokio::test(start_paused = true)]
    async fn webhook_rest_and_backup_actions() {
        let host = Host::new(running(true, 1));
        let url = "https://discord.com/api/webhooks/1/abc";
        let actions = saved(vec![
            SequenceAction::DiscordWebhook(DiscordWebhookAction::default()),
            SequenceAction::DiscordWebhook(DiscordWebhookAction { message: "m".into(), ..Default::default() }),
            SequenceAction::DiscordWebhook(DiscordWebhookAction {
                message: "Up {Reason}".into(),
                discord_web_hook: url.into(),
                cancel_on_failure: true,
            }),
            SequenceAction::RestRequest(RestRequestAction {
                url: "http://localhost/x".into(),
                http_method: 1,
                body: "{servername}".into(),
                headers: "Content-Type:application/json\r\nX-Reason: {Reason}".into(),
                ..Default::default()
            }),
            SequenceAction::BackupServer(BackupServerAction::default()),
        ]);
        execute_sequence(&host, &actions, &args(MainAction::Start)).await.unwrap();
        assert_eq!(
            host.log(),
            [
                format!("webhook {url} Up Update"),
                "rest POST http://localhost/x Exiles Content-Type:application/json\nX-Reason:Update".to_string(),
            ],
            "the placeholder webhook never sends, a running server is not backed up"
        );
        let refused = saved(vec![SequenceAction::BackupServer(BackupServerAction {
            cancel_on_failure: true,
            ..Default::default()
        })]);
        assert_eq!(
            execute_sequence(&host, &refused, &args(MainAction::Start)).await,
            Err(SequenceError::Cancelled("Cannot backup while server is running".into()))
        );
        host.set(None);
        execute_sequence(&host, &refused, &args(MainAction::Start)).await.unwrap();
        assert_eq!(host.log().last().unwrap(), "backup 7");
        let empty_url = saved(vec![SequenceAction::RestRequest(RestRequestAction {
            cancel_on_failure: true,
            ..Default::default()
        })]);
        assert_eq!(
            execute_sequence(&host, &empty_url, &args(MainAction::Start)).await,
            Err(SequenceError::Cancelled("URL is invalid".into()))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn countdown_warns_at_its_times_and_ends_early() {
        let host = Host::new(running(true, 2));
        let countdown = RestartCountdown {
            warnings: vec![
                Warning::new(TimeDelta::minutes(1), "one"),
                Warning::new(TimeDelta::minutes(5), "five"),
                Warning::new(TimeDelta::minutes(3), "three"),
                Warning::new(TimeDelta::zero(), "never"),
            ],
            early_when_empty: true,
        };
        assert_eq!(countdown.length(), TimeDelta::minutes(5));
        let start = host.now_utc();
        let actions =
            vec![RunAction::Countdown(countdown.clone()), RunAction::Saved(SequenceAction::MainAction(SavedMain {}))];
        execute_sequence(&host, &actions, &args(MainAction::Restart)).await.unwrap();
        assert_eq!(host.now_utc() - start, TimeDelta::minutes(5));
        assert_eq!(
            host.log(),
            [
                "broadcast five (Update) true true",
                "broadcast three (Update) true true",
                "broadcast one (Update) true true",
                "main Restart"
            ]
        );

        let host = Host::new(running(true, 2));
        let arguments = args(MainAction::Restart);
        let start = host.now_utc();
        let (result, ()) = tokio::join!(execute_sequence(&host, &actions, &arguments), async {
            tokio::time::sleep(Duration::from_secs(150)).await;
            host.set(running(true, 0));
        });
        result.unwrap();
        let elapsed = host.now_utc() - start;
        assert!(elapsed >= TimeDelta::seconds(150) && elapsed < TimeDelta::seconds(152), "{elapsed}");
        assert_eq!(
            host.log(),
            ["broadcast five (Update) true true", "broadcast three (Update) true true", "main Restart"],
            "the server emptied after 2:30: no more warnings, the restart follows at once"
        );

        let host = Host::new(running(true, 2));
        let (result, ()) = tokio::join!(execute_sequence(&host, &actions, &arguments), async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            host.set(Some(ServerView { state: ProcessState::Crashed, online: false, players: 0, has_rcon: true }));
        });
        result.unwrap();
        assert_eq!(host.log(), ["broadcast five (Update) true true", "main Restart"], "a crash ends the countdown");
    }
}
