//! `boulder bot` with stand-ins (port of the host and tick parts of `BotHostChecks.cs`): exit codes, the lock of the
//! window, nothing touched before the checks passed, the tick with its watchdog, restarts of the bot, a clean end.

use crate::config::DiscordBotConfig;
use crate::connection::{BotCheckItem, DiscordBotProblem, DiscordBotState};
use crate::host::*;
use crate::policy::tests::valid_config;
use crate::secrets::{BotLockGuard, BotTokenStore, EnvironmentSource, ScrambleSecretStore};
use crate::service::{DiscordBotService, DiscordBotStatus};
use crate::token::tests::sample_token;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;

fn fast() -> BotHostTimings {
    BotHostTimings {
        tick_interval: Duration::from_millis(5),
        tick_timeout: Duration::from_secs(2),
        tick_stop_wait: Duration::from_secs(1),
        retry_first: Duration::from_millis(20),
        retry_max: Duration::from_millis(80),
        state_poll: Duration::from_millis(5),
        reminder_every: Duration::from_millis(50),
        stop_limit: Duration::from_secs(5),
    }
}

type OnStart = Box<dyn Fn(usize) -> (DiscordBotState, DiscordBotProblem) + Send + Sync>;

struct FakeBot {
    status: watch::Sender<DiscordBotStatus>,
    starts: AtomicUsize,
    stops: AtomicUsize,
    disposed: AtomicBool,
    on_start: Mutex<OnStart>,
}

impl Default for FakeBot {
    fn default() -> Self {
        Self {
            status: watch::channel(DiscordBotStatus::default()).0,
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            disposed: AtomicBool::new(false),
            on_start: Mutex::new(Box::new(|_| (DiscordBotState::Connected, DiscordBotProblem::None))),
        }
    }
}

impl FakeBot {
    fn set(&self, state: DiscordBotState, problem: DiscordBotProblem) {
        self.status.send_replace(DiscordBotStatus {
            state,
            problem,
            guild_name: Some("Exiles".into()),
            bot_name: Some("Trebuchet".into()),
            ..Default::default()
        });
    }

    fn state(&self) -> DiscordBotState {
        self.status.borrow().state
    }
}

#[async_trait]
impl DiscordBotService for FakeBot {
    fn status(&self) -> DiscordBotStatus {
        self.status.borrow().clone()
    }

    fn watch_status(&self) -> watch::Receiver<DiscordBotStatus> {
        self.status.subscribe()
    }

    async fn start(&self, _: &CancellationToken) {
        let n = self.starts.fetch_add(1, Ordering::SeqCst) + 1;
        let (state, problem) = (self.on_start.lock().unwrap())(n);
        self.set(state, problem);
    }

    async fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.set(DiscordBotState::Stopped, DiscordBotProblem::None);
    }

    async fn apply_settings(&self) {}

    async fn check_security(&self) -> Vec<BotCheckItem> {
        Vec::new()
    }

    async fn dispose(&self) {
        self.disposed.store(true, Ordering::SeqCst);
    }
}

type TickWork = Box<dyn Fn(usize) -> Result<(), String> + Send + Sync>;

struct FakeParts {
    calls: Mutex<Vec<&'static str>>,
    lock: Box<dyn Fn() -> Result<Option<BotLockGuard>, String> + Send + Sync>,
    settings: Box<dyn Fn() -> Result<Option<DiscordBotConfig>, String> + Send + Sync>,
    token: Box<dyn Fn() -> BotHostTokenCheck + Send + Sync>,
    bot: Arc<FakeBot>,
    bot_fails: bool,
    ticks: AtomicUsize,
    attaches: AtomicUsize,
    ticked_before_attach: AtomicBool,
    tick_work: TickWork,
    hang_tick: Option<(usize, Arc<tokio::sync::Notify>)>,
    lock_released: Arc<AtomicBool>,
    launcher_ended: AtomicBool,
}

struct Released(Arc<AtomicBool>);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Default for FakeParts {
    fn default() -> Self {
        let lock_released = Arc::new(AtomicBool::new(false));
        let released = lock_released.clone();
        Self {
            calls: Mutex::new(Vec::new()),
            lock: Box::new(move || Ok(Some(BotLockGuard::new(Box::new(Released(released.clone())))))),
            settings: Box::new(|| Ok(Some(valid_config()))),
            token: Box::new(|| BotHostTokenCheck::Found),
            bot: Arc::new(FakeBot::default()),
            bot_fails: false,
            ticks: AtomicUsize::new(0),
            attaches: AtomicUsize::new(0),
            ticked_before_attach: AtomicBool::new(false),
            tick_work: Box::new(|_| Ok(())),
            hang_tick: None,
            lock_released,
            launcher_ended: AtomicBool::new(false),
        }
    }
}

impl FakeParts {
    fn untouched(&self) -> bool {
        self.attaches.load(Ordering::SeqCst) == 0
            && self.ticks.load(Ordering::SeqCst) == 0
            && !self.calls.lock().unwrap().contains(&"bot")
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl BotHostParts for FakeParts {
    fn edition(&self) -> GameEdition {
        GameEdition::Enhanced
    }

    fn try_lock_installation(&self) -> Result<Option<BotLockGuard>, String> {
        self.calls.lock().unwrap().push("lock");
        (self.lock)()
    }

    fn load_settings(&self) -> Result<Option<DiscordBotConfig>, String> {
        self.calls.lock().unwrap().push("settings");
        (self.settings)()
    }

    fn check_token(&self) -> BotHostTokenCheck {
        self.calls.lock().unwrap().push("token");
        (self.token)()
    }

    async fn attach_running_servers(&self) -> Result<(), String> {
        self.attaches.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn tick(&self) -> Result<(), String> {
        if self.attaches.load(Ordering::SeqCst) == 0 {
            self.ticked_before_attach.store(true, Ordering::SeqCst);
        }
        let n = self.ticks.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some((at, release)) = &self.hang_tick
            && *at == n
        {
            release.notified().await;
        }
        (self.tick_work)(n)
    }

    fn create_bot(&self) -> Result<Arc<dyn DiscordBotService>, String> {
        self.calls.lock().unwrap().push("bot");
        if self.bot_fails {
            return Err("no bot".into());
        }
        Ok(self.bot.clone())
    }

    fn end_launcher(&self) {
        self.launcher_ended.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct ListLog(Mutex<Vec<String>>);

impl ListLog {
    fn contains(&self, text: &str) -> bool {
        self.0.lock().unwrap().iter().any(|l| l.contains(text))
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl BotHostLog for ListLog {
    fn log(&self, _: HostLogLevel, line: &str) {
        self.0.lock().unwrap().push(line.to_string());
    }
}

async fn run_host(parts: Arc<FakeParts>, stop: CancellationToken) -> (i32, Arc<ListLog>) {
    let log = Arc::new(ListLog::default());
    let exit = BotHost::new(parts, log.clone(), fast()).run(stop).await;
    (exit, log)
}

async fn wait_until(condition: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        if condition() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    false
}

#[tokio::test]
async fn nothing_is_touched_before_the_checks_passed() {
    let parts = Arc::new(FakeParts { lock: Box::new(|| Ok(None)), ..Default::default() });
    let (exit, log) = run_host(parts.clone(), CancellationToken::new()).await;
    assert!(exit == BotHostExitCode::AlreadyRunning as i32 && parts.calls() == ["lock"]);
    assert!(log.contains("already runs") && !log.lines().iter().any(|l| l.contains('/') || l.contains('\\')));
    let parts = Arc::new(FakeParts { lock: Box::new(|| Err("no access".into())), ..Default::default() });
    assert_eq!(run_host(parts.clone(), CancellationToken::new()).await.0, BotHostExitCode::AlreadyRunning as i32);
    assert!(!parts.calls().contains(&"settings"));

    let parts = Arc::new(FakeParts { settings: Box::new(|| Ok(None)), ..Default::default() });
    let (exit, log) = run_host(parts.clone(), CancellationToken::new()).await;
    assert!(
        exit == BotHostExitCode::InvalidSettings as i32
            && parts.untouched()
            && parts.lock_released.load(Ordering::SeqCst)
    );
    assert!(log.contains("not set up"));
    let parts = Arc::new(FakeParts { settings: Box::new(|| Err("damaged".into())), ..Default::default() });
    assert!(
        run_host(parts.clone(), CancellationToken::new()).await.0 == BotHostExitCode::InvalidSettings as i32
            && parts.untouched()
    );
    let parts =
        Arc::new(FakeParts { settings: Box::new(|| Ok(Some(DiscordBotConfig::default()))), ..Default::default() });
    let (exit, log) = run_host(parts.clone(), CancellationToken::new()).await;
    assert!(exit == BotHostExitCode::InvalidSettings as i32 && parts.untouched() && !parts.calls().contains(&"token"));
    assert!(log.contains("server ID") && log.contains("super admin") && log.contains("role ID"));
    let parts = Arc::new(FakeParts {
        settings: Box::new(|| {
            let mut everyone = valid_config();
            everyone.allowed_role_ids.push(everyone.guild_id);
            Ok(Some(everyone))
        }),
        ..Default::default()
    });
    let (exit, log) = run_host(parts, CancellationToken::new()).await;
    assert!(exit == BotHostExitCode::InvalidSettings as i32 && log.contains("@everyone"));

    let parts = Arc::new(FakeParts { token: Box::new(|| BotHostTokenCheck::Missing), ..Default::default() });
    let (exit, log) = run_host(parts.clone(), CancellationToken::new()).await;
    assert!(exit == BotHostExitCode::NoToken as i32 && parts.untouched() && log.contains("TREBUCHET_DISCORD_TOKEN"));
    let folder = tempfile::tempdir().unwrap();
    let environment: EnvironmentSource = Arc::new(|_| Some("Bot not-a-token-SECRETPART".into()));
    let store = BotTokenStore::new(
        folder.path().join("missing.token"),
        Some(Arc::new(ScrambleSecretStore)),
        environment.clone(),
    );
    let check = check_token(&store, &environment);
    let parts = Arc::new(FakeParts { token: Box::new(move || check), ..Default::default() });
    let (exit, log) = run_host(parts, CancellationToken::new()).await;
    assert!(
        exit == BotHostExitCode::NoToken as i32 && log.contains("holds no bot token") && !log.contains("SECRETPART")
    );
    let token = sample_token();
    let found: EnvironmentSource = Arc::new(move |_| Some(token.clone()));
    let nothing: EnvironmentSource = Arc::new(|_| None);
    assert_eq!(
        check_token(&BotTokenStore::new(folder.path().join("x.token"), None, found), &nothing),
        BotHostTokenCheck::Found
    );
    assert_eq!(
        check_token(&BotTokenStore::new(folder.path().join("x.token"), None, nothing.clone()), &nothing),
        BotHostTokenCheck::Missing
    );

    let parts = Arc::new(FakeParts::default());
    let early = CancellationToken::new();
    early.cancel();
    assert!(run_host(parts.clone(), early).await.0 == BotHostExitCode::Stopped as i32 && parts.untouched());

    // Settings files: missing ones are not created, damaged ones are left alone.
    let path = folder.path().join("discord-bot.enhanced.json");
    assert!(load_settings_file(&path).unwrap().is_none() && !path.exists());
    std::fs::write(&path, "{ damaged").unwrap();
    assert!(load_settings_file(&path).is_err() && std::fs::read_to_string(&path).unwrap() == "{ damaged");
}

#[tokio::test]
async fn a_bot_that_does_not_start_ends_the_host() {
    for (problem, expected) in [
        (DiscordBotProblem::TokenInUse, BotHostExitCode::TokenInUse),
        (DiscordBotProblem::NoToken, BotHostExitCode::NoToken),
        (DiscordBotProblem::InvalidSettings, BotHostExitCode::InvalidSettings),
        (DiscordBotProblem::LoginFailed, BotHostExitCode::StartFailed),
        (DiscordBotProblem::GuildNotFound, BotHostExitCode::StartFailed),
        (DiscordBotProblem::Unknown, BotHostExitCode::StartFailed),
    ] {
        let parts = Arc::new(FakeParts::default());
        *parts.bot.on_start.lock().unwrap() = Box::new(move |_| (DiscordBotState::Error, problem));
        let (exit, log) = run_host(parts.clone(), CancellationToken::new()).await;
        assert_eq!(exit, expected as i32, "{problem}");
        assert!(parts.bot.stops.load(Ordering::SeqCst) >= 1 && parts.bot.disposed.load(Ordering::SeqCst));
        assert!(parts.launcher_ended.load(Ordering::SeqCst) && parts.lock_released.load(Ordering::SeqCst));
        assert!(log.contains("did not start"));
    }
    let parts = Arc::new(FakeParts { bot_fails: true, ..Default::default() });
    assert!(run_host(parts.clone(), CancellationToken::new()).await.0 == BotHostExitCode::StartFailed as i32);
    assert!(parts.launcher_ended.load(Ordering::SeqCst));
}

#[tokio::test]
async fn the_normal_run_and_its_end() {
    let parts = Arc::new(FakeParts::default());
    let stop = CancellationToken::new();
    let log = Arc::new(ListLog::default());
    let host = BotHost::new(parts.clone(), log.clone(), fast());
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(
        wait_until(|| parts.ticks.load(Ordering::SeqCst) >= 3 && parts.bot.state() == DiscordBotState::Connected).await
    );
    assert!(!run.is_finished() && !parts.lock_released.load(Ordering::SeqCst));
    stop.cancel();
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), run).await.unwrap().unwrap(), 0);
    let ticks = parts.ticks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(parts.ticks.load(Ordering::SeqCst), ticks, "No tick after the end");
    assert!(parts.attaches.load(Ordering::SeqCst) == 1 && !parts.ticked_before_attach.load(Ordering::SeqCst));
    assert!(parts.bot.stops.load(Ordering::SeqCst) >= 1 && parts.bot.disposed.load(Ordering::SeqCst));
    assert!(parts.launcher_ended.load(Ordering::SeqCst) && parts.lock_released.load(Ordering::SeqCst));
    assert!(
        log.contains("connected to Exiles as Trebuchet") && log.contains("servers keep running"),
        "{:?}",
        log.lines()
    );
}

#[tokio::test]
async fn failing_and_hung_ticks_do_not_end_the_host() {
    let parts = Arc::new(FakeParts {
        tick_work: Box::new(|n| if n % 2 == 0 { Err("tick broke".into()) } else { Ok(()) }),
        ..Default::default()
    });
    let stop = CancellationToken::new();
    let log = Arc::new(ListLog::default());
    let host = BotHost::new(parts.clone(), log.clone(), fast());
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(wait_until(|| parts.ticks.load(Ordering::SeqCst) >= 6).await && !run.is_finished());
    stop.cancel();
    assert_eq!(run.await.unwrap(), 0);
    assert!(log.contains("tick broke"));

    let release = Arc::new(tokio::sync::Notify::new());
    let parts = Arc::new(FakeParts { hang_tick: Some((2, release.clone())), ..Default::default() });
    let stop = CancellationToken::new();
    let log = Arc::new(ListLog::default());
    let host =
        BotHost::new(parts.clone(), log.clone(), BotHostTimings { tick_timeout: Duration::from_millis(100), ..fast() });
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(wait_until(|| log.contains("did not complete within")).await);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(parts.ticks.load(Ordering::SeqCst), 2, "A hung tick is skipped, not stacked");
    stop.cancel();
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), run).await.unwrap().unwrap(), 0);
    assert!(parts.launcher_ended.load(Ordering::SeqCst));
    release.notify_one();
}

#[tokio::test]
async fn the_bot_is_started_again_after_it_lost_discord() {
    let parts = Arc::new(FakeParts::default());
    *parts.bot.on_start.lock().unwrap() = Box::new(|n| {
        if n < 3 {
            (DiscordBotState::Error, DiscordBotProblem::ConnectionLost)
        } else {
            (DiscordBotState::Connected, DiscordBotProblem::None)
        }
    });
    let stop = CancellationToken::new();
    let host = BotHost::new(parts.clone(), Arc::new(ListLog::default()), fast());
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(wait_until(|| parts.bot.state() == DiscordBotState::Connected).await && !run.is_finished());
    assert_eq!(parts.bot.starts.load(Ordering::SeqCst), 3);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(parts.bot.starts.load(Ordering::SeqCst), 3, "A connected bot is not started again");
    stop.cancel();
    assert_eq!(run.await.unwrap(), 0);

    // Lost later and refused then: no more tries, the tick goes on, the log reminds.
    let parts = Arc::new(FakeParts::default());
    *parts.bot.on_start.lock().unwrap() = Box::new(|n| {
        if n == 1 {
            (DiscordBotState::Connected, DiscordBotProblem::None)
        } else {
            (DiscordBotState::Error, DiscordBotProblem::LoginFailed)
        }
    });
    let stop = CancellationToken::new();
    let log = Arc::new(ListLog::default());
    let host = BotHost::new(parts.clone(), log.clone(), fast());
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(wait_until(|| parts.bot.state() == DiscordBotState::Connected).await);
    parts.bot.set(DiscordBotState::Error, DiscordBotProblem::ConnectionLost);
    assert!(wait_until(|| parts.bot.status().problem == DiscordBotProblem::LoginFailed).await);
    let ticks = parts.ticks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        parts.bot.starts.load(Ordering::SeqCst) == 2
            && parts.ticks.load(Ordering::SeqCst) > ticks
            && !run.is_finished()
    );
    assert!(log.contains("Discord refused the token"));
    assert!(wait_until(|| log.contains("The Discord bot is not running")).await);
    stop.cancel();
    assert_eq!(run.await.unwrap(), 0);

    // The server reported missing after a good start: looked for again.
    let parts = Arc::new(FakeParts::default());
    let stop = CancellationToken::new();
    let host = BotHost::new(parts.clone(), Arc::new(ListLog::default()), fast());
    let run_stop = stop.clone();
    let run = tokio::spawn(async move { host.run(run_stop).await });
    assert!(wait_until(|| parts.bot.state() == DiscordBotState::Connected).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    parts.bot.set(DiscordBotState::Error, DiscordBotProblem::GuildNotFound);
    assert!(
        wait_until(|| parts.bot.starts.load(Ordering::SeqCst) == 2 && parts.bot.state() == DiscordBotState::Connected)
            .await
    );
    assert!(!run.is_finished());
    stop.cancel();
    assert_eq!(run.await.unwrap(), 0);
}

#[test]
fn problems_and_issues_in_words() {
    assert!(describe_problem(DiscordBotProblem::LoginFailed).starts_with("Discord refused the token"));
    assert_eq!(describe_problem(DiscordBotProblem::Unknown), "the start failed");
    let issue = crate::policy::BotConfigIssue {
        kind: crate::policy::BotConfigIssueKind::InvalidId,
        detail: format!("x {}", sample_token()),
    };
    assert!(describe_issue(&issue).contains(crate::token::redactor::REPLACEMENT));
    assert_eq!(INSTALLATION_MUTEX_NAME, "TotTrebuchet");
}
