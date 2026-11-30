//! `boulder bot` (port of `Boulder/BotHost.cs` and `BotHostCommand`): the Discord bot without the window. The launcher
//! runs headless with its tick, the servers that run are attached, the bot starts again after it lost Discord, and
//! Ctrl+C ends it. It shares the installation lock (`TotTrebuchet`) with the window: never both at once.

use crate::lamb::Session;
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_discord::host::{BotHostTokenCheck, check_token};
use trebuchet_discord::secrets::process_environment;
use trebuchet_discord::{
    BotHost, BotHostParts, BotHostTimings, BotLockGuard, BotTokenStore, DiscordBot, DiscordBotConfig, DiscordBotParts,
    DiscordBotService, OsTokenLocks, SecretStore, TwilightConnector,
};
use trebuchet_launcher::{LauncherBotActions, LauncherHandle, LauncherThread, SettingsStore};

/// Runs the host until Ctrl+C; the exit code of `BotHostExitCode`.
pub async fn run(edition: GameEdition, experiment: bool) -> i32 {
    let session = match Session::open(edition) {
        Ok(session) => session,
        Err(e) => {
            tracing::error!("{e}");
            return 1;
        }
    };
    let settings_path = DiscordBotConfig::path_in(&trebuchet_data::files::app_config_dir(), edition);
    let config_path = trebuchet_data::files::config_path(&trebuchet_data::files::app_config_dir(), edition);
    let store = SettingsStore::with_path(session.config.clone(), config_path);
    let (thread, store) = match crate::lamb::start_launcher(edition, &session.paths, store, experiment) {
        Ok(started) => started,
        Err(e) => {
            tracing::error!("The launcher could not start: {e}");
            return 1;
        }
    };
    let runtime = tokio::runtime::Handle::current();
    let bridge = LauncherBotActions::new(thread.handle.clone(), store.clone(), edition, &runtime);
    // The Mod API pushes as in the window (it is off until switched on in its settings).
    let modapi = crate::modapi::publisher(edition, bridge.clone(), store);
    if let Some(publisher) = &modapi {
        publisher.start(&runtime);
    }
    let log_dir = trebuchet_support::logging::default_log_dir()
        .unwrap_or_else(|| trebuchet_data::files::app_config_dir().join("logs"));
    let parts = Arc::new(HostParts {
        edition,
        handle: thread.handle.clone(),
        thread: Mutex::new(Some(thread)),
        token_path: DiscordBotConfig::token_path(&settings_path),
        settings_path,
        bridge,
        audit: Arc::new(trebuchet_discord::audit::BotAuditLog::new(log_dir, 200)),
    });
    let stop = CancellationToken::new();
    let ctrl_c = stop.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c.cancel();
        }
    });
    let host = BotHost::new(parts, Arc::new(trebuchet_discord::host::TracingHostLog), BotHostTimings::default());
    let code = host.run(stop).await;
    if let Some(publisher) = modapi {
        publisher.shutdown();
    }
    code
}

/// DPAPI for the current user on Windows; elsewhere the token comes from `TREBUCHET_DISCORD_TOKEN`.
fn protector() -> Option<Arc<dyn SecretStore>> {
    if cfg!(windows) { Some(Arc::new(trebuchet_discord::DpapiSecretStore)) } else { None }
}

struct HostParts {
    edition: GameEdition,
    handle: LauncherHandle,
    thread: Mutex<Option<LauncherThread>>,
    settings_path: PathBuf,
    token_path: PathBuf,
    bridge: Arc<LauncherBotActions>,
    audit: Arc<trebuchet_discord::audit::BotAuditLog>,
}

#[async_trait]
impl BotHostParts for HostParts {
    fn edition(&self) -> GameEdition {
        self.edition
    }

    fn try_lock_installation(&self) -> Result<Option<BotLockGuard>, String> {
        trebuchet_os::instance::NamedMutex::try_acquire(trebuchet_os::instance::INSTALLATION_MUTEX_NAME)
            .map(|mutex| mutex.map(|m| BotLockGuard::new(Box::new(m))))
            .map_err(|e| e.to_string())
    }

    fn load_settings(&self) -> Result<Option<DiscordBotConfig>, String> {
        if !self.settings_path.is_file() {
            return Ok(None);
        }
        DiscordBotConfig::load_strict(&self.settings_path).map(Some).map_err(|e| e.to_string())
    }

    fn check_token(&self) -> BotHostTokenCheck {
        let environment = process_environment();
        check_token(&BotTokenStore::new(&self.token_path, protector(), environment.clone()), &environment)
    }

    async fn attach_running_servers(&self) -> Result<(), String> {
        self.handle.attach_running_servers().await.map_err(|e| e.to_string())
    }

    async fn tick(&self) -> Result<(), String> {
        self.handle.tick().await.map_err(|e| e.to_string())
    }

    fn create_bot(&self) -> Result<Arc<dyn DiscordBotService>, String> {
        let config = self.load_settings()?.ok_or("no bot settings")?;
        let protector = protector();
        let bot = DiscordBot::new(DiscordBotParts {
            config: Arc::new(Mutex::new(config)),
            tokens: BotTokenStore::new(&self.token_path, protector.clone(), process_environment()),
            token_locks: Arc::new(OsTokenLocks),
            audit: self.audit.clone(),
            actions: self.bridge.clone(),
            mod_updates: Some(self.bridge.clone()),
            connector: Arc::new(TwilightConnector),
            webhooks: Some(trebuchet_discord::secrets::BotWebhooks::for_token_path(&self.token_path, protector)),
            webhook_client: None,
            avatar_source: None,
            clock: None,
        });
        Ok(Arc::new(bot))
    }

    fn end_launcher(&self) {
        if let Some(thread) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            thread.shutdown();
        }
    }
}
