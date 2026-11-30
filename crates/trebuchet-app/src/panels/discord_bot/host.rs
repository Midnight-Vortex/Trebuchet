//! Owns the Discord bot of the window (port of `DiscordBotHost`): creates it on first use, starts it with Trebuchet when
//! that is switched on, and stops it when Trebuchet exits. A bot that can not even be created leaves the rest of
//! Trebuchet working: the panel shows the error instead. Every call runs on the runtime of the flows, so Discord never
//! holds up the window.

use super::settings_file::DiscordBotSettingsFile;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use trebuchet_discord::audit::BotAuditLog;
use trebuchet_discord::secrets::{BotTokenStore, BotWebhooks, SecretStore, process_environment};
use trebuchet_discord::{
    BotActions, BotCheckItem, BotModUpdates, BotPolicy, DiscordBot, DiscordBotParts, DiscordBotProblem,
    DiscordBotService, OsTokenLocks, TwilightConnector,
};

/// Makes the bot (the service registration of the original); an error is shown by the panel.
pub type BotFactory = Box<dyn Fn() -> Result<Arc<dyn DiscordBotService>, String> + Send + Sync>;

/// Why the host did not do what it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    /// Settings not readable, the bot could not be created, or Trebuchet exits (`ServiceUnavailable`).
    Unavailable,
    /// The security check took too long.
    Timeout,
}

/// What the bot of the window needs of the launcher (`IBotActions`, `IBotModUpdates`).
#[derive(Clone)]
pub struct BotLauncher {
    pub actions: Arc<dyn BotActions>,
    pub mod_updates: Arc<dyn BotModUpdates>,
}

impl BotLauncher {
    /// One adapter for both, like `trebuchet_launcher::LauncherBotActions`.
    #[allow(dead_code)] // Called by the app once the launcher exists.
    pub fn of<T: BotActions + BotModUpdates + 'static>(bridge: Arc<T>) -> Self {
        Self { actions: bridge.clone(), mod_updates: bridge }
    }
}

/// The real bot: twilight, DPAPI on Windows, the machine wide token lock (`AddSingleton<IDiscordBotService,
/// DiscordBotService>`).
pub fn real_bot(
    settings: &DiscordBotSettingsFile,
    audit: Arc<BotAuditLog>,
    launcher: BotLauncher,
    rt: tokio::runtime::Handle,
) -> BotFactory {
    let config = settings.config.clone();
    let token_path = settings.token_path.clone();
    Box::new(move || {
        // The bot starts its background tasks on the runtime it is made in.
        let _runtime = rt.enter();
        let protector = secret_protector();
        let bot = DiscordBot::new(DiscordBotParts {
            config: config.clone(),
            tokens: BotTokenStore::new(&token_path, protector.clone(), process_environment()),
            token_locks: Arc::new(OsTokenLocks),
            audit: audit.clone(),
            actions: launcher.actions.clone(),
            mod_updates: Some(launcher.mod_updates.clone()),
            connector: Arc::new(TwilightConnector),
            webhooks: Some(BotWebhooks::for_token_path(&token_path, protector)),
            webhook_client: None,
            avatar_source: None,
            clock: None,
        });
        Ok(Arc::new(bot) as Arc<dyn DiscordBotService>)
    })
}

/// DPAPI for the current user on Windows; elsewhere nothing is stored and the token comes from the environment
/// (`BotTokenStore`: `OperatingSystem.IsWindows() ? new DpapiSecretProtector() : null`).
pub fn secret_protector() -> Option<Arc<dyn SecretStore>> {
    if cfg!(windows) { Some(Arc::new(trebuchet_discord::DpapiSecretStore)) } else { None }
}

#[derive(Default)]
struct Created {
    done: bool,
    service: Option<Arc<dyn DiscordBotService>>,
}

/// The bot of the window (`DiscordBotHost`).
pub struct DiscordBotHost {
    settings: Arc<DiscordBotSettingsFile>,
    factory: BotFactory,
    rt: tokio::runtime::Handle,
    stopping: CancellationToken,
    created: Mutex<Created>,
    creation_failed: AtomicBool,
    auto_start_skipped: AtomicBool,
    shut_down: AtomicBool,
    /// Right after a restart of Trebuchet the old instance may still hold the token for a moment.
    token_in_use_retry_delay: Duration,
    token_in_use_attempts: u32,
}

impl DiscordBotHost {
    pub fn new(settings: Arc<DiscordBotSettingsFile>, factory: BotFactory, rt: tokio::runtime::Handle) -> Self {
        Self {
            settings,
            factory,
            rt,
            stopping: CancellationToken::new(),
            created: Mutex::new(Created::default()),
            creation_failed: AtomicBool::new(false),
            auto_start_skipped: AtomicBool::new(false),
            shut_down: AtomicBool::new(false),
            token_in_use_retry_delay: Duration::from_secs(10),
            token_in_use_attempts: 3,
        }
    }

    /// Another wait and number of tries for a token still held by the previous Trebuchet (tests).
    #[cfg(test)]
    pub fn with_token_retry(mut self, delay: Duration, attempts: u32) -> Self {
        self.token_in_use_retry_delay = delay;
        self.token_in_use_attempts = attempts;
        self
    }

    /// The bot, created on first use; `None` when it could not be created or Trebuchet exits (`Service`).
    pub fn service(&self) -> Option<Arc<dyn DiscordBotService>> {
        let mut created = self.created.lock().unwrap_or_else(|e| e.into_inner());
        if !created.done && !self.is_shut_down() {
            created.done = true;
            match (self.factory)() {
                Ok(service) => created.service = Some(service),
                Err(error) => {
                    self.creation_failed.store(true, Ordering::SeqCst);
                    tracing::error!("The Discord bot could not be created: {error}");
                }
            }
        }
        if self.is_shut_down() { None } else { created.service.clone() }
    }

    /// The bot if it exists already; never creates it (`CreatedService`).
    pub fn created_service(&self) -> Option<Arc<dyn DiscordBotService>> {
        self.created.lock().ok().and_then(|c| c.service.clone())
    }

    pub fn creation_failed(&self) -> bool {
        self.creation_failed.load(Ordering::SeqCst)
    }

    /// "Start with Trebuchet" is on, but the saved settings were not valid: not started.
    pub fn auto_start_skipped(&self) -> bool {
        self.auto_start_skipped.load(Ordering::SeqCst)
    }

    pub fn is_shut_down(&self) -> bool {
        self.shut_down.load(Ordering::SeqCst)
    }

    /// Start, stop and the check are possible: settings readable, bot created, Trebuchet not exiting
    /// (`IsAvailable`).
    pub fn is_available(&self) -> bool {
        self.settings.is_loaded() && !self.is_shut_down() && self.service().is_some()
    }

    /// Starts the bot when "start with Trebuchet" is on and the settings are valid. Never fails, never asks
    /// (`AutoStartAsync`).
    pub async fn auto_start(&self) {
        if !self.settings.is_loaded() || self.is_shut_down() {
            return;
        }
        let (auto_start, valid) = {
            let config = self.settings.lock();
            (config.auto_start, BotPolicy::create(Some(&config)).is_valid())
        };
        if !auto_start {
            return;
        }
        if !valid {
            self.auto_start_skipped.store(true, Ordering::SeqCst);
            tracing::warn!("The Discord bot is not started with Trebuchet: its settings are not valid");
            return;
        }
        let Some(service) = self.service() else { return };
        tracing::info!("Starting the Discord bot with Trebuchet");
        for attempt in 1.. {
            service.start(&self.stopping).await;
            if self.stopping.is_cancelled()
                || service.status().problem != DiscordBotProblem::TokenInUse
                || attempt >= self.token_in_use_attempts
            {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(self.token_in_use_retry_delay) => {}
                () = self.stopping.cancelled() => return,
            }
        }
    }

    pub async fn start(&self) -> Result<(), HostError> {
        let service = self.available()?;
        service.start(&self.stopping).await;
        Ok(())
    }

    pub async fn stop(&self) -> Result<(), HostError> {
        self.available()?.stop().await;
        Ok(())
    }

    pub async fn reconnect(&self) -> Result<(), HostError> {
        let service = self.available()?;
        service.stop().await;
        service.start(&self.stopping).await;
        Ok(())
    }

    /// The panel saved the settings: the running bot takes them over without a reconnect (`ApplySettingsAsync`).
    pub async fn apply_settings(&self) -> Result<(), HostError> {
        if self.created_service().is_none() || self.is_shut_down() {
            return Ok(());
        }
        self.available()?.apply_settings().await;
        Ok(())
    }

    /// The "check security" list, at most `timeout` long (`CheckSecurityAsync`).
    pub async fn check_security(&self, timeout: Duration) -> Result<Vec<BotCheckItem>, HostError> {
        let service = self.available()?;
        tokio::select! {
            items = tokio::time::timeout(timeout, service.check_security()) => items.map_err(|_| HostError::Timeout),
            () = self.stopping.cancelled() => Err(HostError::Unavailable),
        }
    }

    /// Trebuchet exits: the bot disconnects. Waits at most `timeout`, so a hanging connection can not keep Trebuchet
    /// open. Safe to call more than once. Call it from the window thread, never from a task of the runtime.
    pub fn shutdown(&self, timeout: Duration) {
        if self.shut_down.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stopping.cancel();
        let Some(service) = self.created_service() else { return };
        let (done, finished) = std::sync::mpsc::channel();
        self.rt.spawn(async move {
            service.dispose().await;
            let _ = done.send(());
        });
        match finished.recv_timeout(timeout) {
            Ok(()) => tracing::info!("Discord bot stopped"),
            Err(_) => tracing::warn!("The Discord bot did not stop within {} s", timeout.as_secs_f32()),
        }
    }

    fn available(&self) -> Result<Arc<dyn DiscordBotService>, HostError> {
        if !self.settings.is_loaded() || self.is_shut_down() {
            return Err(HostError::Unavailable);
        }
        self.service().ok_or(HostError::Unavailable)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::panels::discord_bot::editor::tests::valid_config;
    use std::future::Future;
    use std::path::Path;
    use std::pin::Pin;
    use std::sync::atomic::AtomicU32;
    use tokio::sync::watch;
    use trebuchet_discord::{DiscordBotConfig, DiscordBotState, DiscordBotStatus};

    type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

    /// A bot that only counts (the `FakeBot` of the original checks).
    pub struct FakeBot {
        pub starts: AtomicU32,
        pub stops: AtomicU32,
        pub applies: AtomicU32,
        pub disposals: AtomicU32,
        pub hang_on_dispose: AtomicBool,
        pub problem: Mutex<DiscordBotProblem>,
        pub checks: Mutex<Vec<BotCheckItem>>,
        status: watch::Sender<DiscordBotStatus>,
    }

    impl Default for FakeBot {
        fn default() -> Self {
            Self {
                starts: AtomicU32::new(0),
                stops: AtomicU32::new(0),
                applies: AtomicU32::new(0),
                disposals: AtomicU32::new(0),
                hang_on_dispose: AtomicBool::new(false),
                problem: Mutex::new(DiscordBotProblem::None),
                checks: Mutex::new(Vec::new()),
                status: watch::channel(DiscordBotStatus { latency_ms: -1, ..Default::default() }).0,
            }
        }
    }

    impl FakeBot {
        pub fn count(counter: &AtomicU32) -> u32 {
            counter.load(Ordering::SeqCst)
        }

        fn set(&self, state: DiscordBotState) {
            let problem = self.problem.lock().map(|p| *p).unwrap_or_default();
            self.status.send_modify(|s| {
                s.state = state;
                s.problem = problem;
            });
        }
    }

    // The trait is declared with `async_trait`; these are the methods it expects, written out.
    impl DiscordBotService for FakeBot {
        fn status(&self) -> DiscordBotStatus {
            self.status.borrow().clone()
        }

        fn watch_status(&self) -> watch::Receiver<DiscordBotStatus> {
            self.status.subscribe()
        }

        fn start<'life0, 'life1, 'async_trait>(
            &'life0 self,
            _token: &'life1 CancellationToken,
        ) -> Boxed<'async_trait, ()>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.starts.fetch_add(1, Ordering::SeqCst);
                let failed = self.problem.lock().map(|p| *p != DiscordBotProblem::None).unwrap_or(true);
                self.set(if failed { DiscordBotState::Error } else { DiscordBotState::Connected });
            })
        }

        fn stop<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, ()>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.stops.fetch_add(1, Ordering::SeqCst);
                self.set(DiscordBotState::Stopped);
            })
        }

        fn apply_settings<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, ()>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.applies.fetch_add(1, Ordering::SeqCst);
            })
        }

        fn check_security<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, Vec<BotCheckItem>>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move { self.checks.lock().map(|c| c.clone()).unwrap_or_default() })
        }

        fn dispose<'life0, 'async_trait>(&'life0 self) -> Boxed<'async_trait, ()>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.disposals.fetch_add(1, Ordering::SeqCst);
                if self.hang_on_dispose.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
            })
        }
    }

    /// The adapter of the launcher fits the bot of the window (checked by the compiler).
    #[allow(dead_code)]
    fn the_launcher_adapter_fits(bridge: Arc<trebuchet_launcher::LauncherBotActions>) -> BotLauncher {
        BotLauncher::of(bridge)
    }

    pub fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    pub fn host_of(
        settings: DiscordBotSettingsFile,
        rt: &tokio::runtime::Runtime,
        broken: bool,
    ) -> (Arc<DiscordBotHost>, Arc<FakeBot>) {
        let bot = Arc::new(FakeBot::default());
        let made = bot.clone();
        let factory: BotFactory =
            Box::new(
                move || {
                    if broken { Err("broken".into()) } else { Ok(made.clone() as Arc<dyn DiscordBotService>) }
                },
            );
        let host = DiscordBotHost::new(Arc::new(settings), factory, rt.handle().clone())
            .with_token_retry(Duration::from_millis(1), 3);
        (Arc::new(host), bot)
    }

    fn settings(root: &Path, name: &str, auto_start: bool, valid: bool) -> DiscordBotSettingsFile {
        let path = root.join(format!("{name}.json"));
        let mut config = if valid { valid_config(&path) } else { DiscordBotConfig::create(&path) };
        config.auto_start = auto_start;
        config.save().unwrap();
        DiscordBotSettingsFile::load(&path)
    }

    #[test]
    fn the_bot_starts_with_trebuchet_only_with_valid_settings() {
        let root = tempfile::tempdir().unwrap();
        let rt = runtime();
        let (off, off_bot) = host_of(settings(root.path(), "auto-off", false, true), &rt, false);
        rt.block_on(off.auto_start());
        assert!(FakeBot::count(&off_bot.starts) == 0 && !off.auto_start_skipped(), "Not by default");

        let (invalid, invalid_bot) = host_of(settings(root.path(), "auto-invalid", true, false), &rt, false);
        rt.block_on(invalid.auto_start());
        assert!(FakeBot::count(&invalid_bot.starts) == 0 && invalid.auto_start_skipped(), "The panel can say so");

        let (auto, auto_bot) = host_of(settings(root.path(), "auto-on", true, true), &rt, false);
        rt.block_on(auto.auto_start());
        assert_eq!(FakeBot::count(&auto_bot.starts), 1, "Valid settings with \"start with Trebuchet\" start the bot");

        let (busy, busy_bot) = host_of(settings(root.path(), "auto-busy", true, true), &rt, false);
        if let Ok(mut p) = busy_bot.problem.lock() {
            *p = DiscordBotProblem::TokenInUse;
        }
        rt.block_on(busy.auto_start());
        assert_eq!(FakeBot::count(&busy_bot.starts), 3, "A token still held by the previous Trebuchet is tried again");
    }

    #[test]
    fn unreadable_settings_and_a_broken_bot_start_nothing() {
        let root = tempfile::tempdir().unwrap();
        let rt = runtime();
        let newer = root.path().join("auto-unreadable.json");
        std::fs::write(&newer, "{ \"AutoStart\": true, \"GuildId\": [1] }").unwrap();
        let (unreadable, unreadable_bot) = host_of(DiscordBotSettingsFile::load(&newer), &rt, false);
        rt.block_on(unreadable.auto_start());
        assert!(FakeBot::count(&unreadable_bot.starts) == 0 && !unreadable.is_available());
        assert_eq!(rt.block_on(unreadable.start()), Err(HostError::Unavailable), "Not by hand either");
        assert_eq!(FakeBot::count(&unreadable_bot.starts), 0);

        let (broken, _) = host_of(settings(root.path(), "broken", true, true), &rt, true);
        rt.block_on(broken.auto_start());
        assert!(broken.service().is_none() && broken.creation_failed() && !broken.is_available());
        assert_eq!(rt.block_on(broken.start()), Err(HostError::Unavailable), "Starting it reports it");
    }

    #[test]
    fn start_apply_and_exit() {
        let root = tempfile::tempdir().unwrap();
        let rt = runtime();
        let (manual, bot) = host_of(settings(root.path(), "manual", false, true), &rt, false);
        assert!(manual.created_service().is_none(), "Created on first use");
        assert_eq!(rt.block_on(manual.apply_settings()), Ok(()), "Nothing to apply to before it exists");
        assert_eq!(FakeBot::count(&bot.applies), 0);
        rt.block_on(manual.start()).unwrap();
        rt.block_on(manual.apply_settings()).unwrap();
        assert!(FakeBot::count(&bot.starts) == 1 && FakeBot::count(&bot.applies) == 1 && manual.is_available());
        rt.block_on(manual.reconnect()).unwrap();
        assert!(FakeBot::count(&bot.stops) == 1 && FakeBot::count(&bot.starts) == 2, "Reconnect stops and starts");
        if let Ok(mut checks) = bot.checks.lock() {
            checks.push(BotCheckItem::new(
                trebuchet_discord::BotCheckKind::Token,
                trebuchet_discord::BotCheckStatus::Ok,
                "",
            ));
        }
        assert_eq!(rt.block_on(manual.check_security(Duration::from_secs(5))).map(|c| c.len()), Ok(1));
        manual.shutdown(Duration::from_secs(2));
        manual.shutdown(Duration::from_secs(2));
        assert!(
            FakeBot::count(&bot.disposals) == 1 && manual.is_shut_down() && !manual.is_available(),
            "Exiting disposes the bot once"
        );
        assert_eq!(rt.block_on(manual.start()), Err(HostError::Unavailable));
        assert_eq!(FakeBot::count(&bot.starts), 2, "Nothing starts the bot while Trebuchet exits");

        let (hanging, hanging_bot) = host_of(settings(root.path(), "hanging", false, true), &rt, false);
        let _ = hanging.service();
        hanging_bot.hang_on_dispose.store(true, Ordering::SeqCst);
        let watch = std::time::Instant::now();
        hanging.shutdown(Duration::from_millis(300));
        assert!(watch.elapsed() < Duration::from_secs(5), "A bot that does not stop can not keep Trebuchet open");
    }
}
