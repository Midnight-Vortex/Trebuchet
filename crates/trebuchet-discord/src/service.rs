//! The Discord bot (port of `DiscordBotService.cs`): one outgoing gateway connection with the Guilds intent only, the
//! slash commands of the one configured server, the interactions (decided by
//! [`BotInteractionHandler`]), the status messages, the audit feed, the community
//! log, the mod update log and the identity of the bot account. It starts only with valid settings, a token no other
//! Trebuchet uses and the configured server present, and leaves every other server. Saved settings apply without a
//! reconnect. Nothing it logs or exposes holds the token, and nothing it does blocks or fails into the launcher.
//!
//! [`DiscordBot::new`] must be called inside a Tokio runtime (it starts its background tasks there).

use crate::actions::{BotActions, BotModUpdates};
use crate::audit::{BotAuditEntry, BotAuditLog, BotAuditResult};
use crate::audit_feed::{AUDIT_SPACING, BotAuditChannelFeed, PolicySource};
use crate::board::{BoardTimings, BotStatusBoard};
use crate::channel::{ChannelTransport, GuardedChannelClient};
use crate::command::bot_id;
use crate::command_registry::build_commands;
use crate::community_log::{BotCommunityLog, COMMUNITY_SPACING};
use crate::config::DiscordBotConfig;
use crate::connection::{
    BotCheckItem, BotCheckKind, BotCheckStatus, BotConnectionEvent, DiscordBotProblem, DiscordBotState, next_state,
    plan_guilds,
};
use crate::discord_log::clean_line;
use crate::gate::BotGuard;
use crate::handler::{BotInteractionHandler, slash_commands};
use crate::identity::{
    BotAccountClient, BotAccountIdentity, BotAccountIdentityStore, BotAvatarImage, BotAvatarSource, HttpBotAvatarSource,
};
use crate::input_rules::sanitize_for_log;
use crate::interaction::{BotAckKind, BotChannelClient, BotError, BotSettings, clean_roles};
use crate::mod_updates::{BotModUpdateLog, BotModUpdateStore};
use crate::policy::{BotConfigIssue, BotPolicy};
use crate::questions::BotPendingActions;
use crate::render::OutgoingMessage;
use crate::responder::DiscordResponder;
use crate::secrets::{BotLockGuard, BotTokenLocks, BotTokenStore, BotWebhooks, WebhookSource};
use crate::security::{BotSecurityInput, build_security_checks};
use crate::status_message::BotStatusMessage;
use crate::texts::BotTexts;
use crate::token::token_lock_name;
use crate::transport::{
    DiscordConnector, DiscordSession, GatewayEvent, IncomingInteraction, LibraryLogLevel, LoginFailure,
};
use crate::util::{Clock, UtcTime, to_std};
use crate::webhook::{BotWebhookClient, HttpBotWebhookClient};
use async_trait::async_trait;
use chrono::Utc;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, Semaphore, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// No ready within this time is a lost connection (the gateway keeps trying) (`ConnectDeadline`).
pub const CONNECT_DEADLINE: Duration = Duration::from_secs(60);
/// The refresh loop looks at least this often while not connected (`RefreshInterval`).
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(10);
const COMMAND_RETRY_INTERVAL: Duration = Duration::from_secs(60);
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const ROLE_FETCH_TIMEOUT: Duration = Duration::from_secs(5);
/// A lazily acknowledged interaction is acknowledged after this long (`LazyAckLimit`).
pub const LAZY_ACK_LIMIT: Duration = Duration::from_millis(1500);
/// More interactions at once are dropped (`MaxInteractionsInFlight`).
pub const MAX_INTERACTIONS_IN_FLIGHT: usize = 32;

/// The settings of the bot, shared with the panel (it edits them; the bot reads them under the lock).
pub type SharedBotConfig = Arc<Mutex<DiscordBotConfig>>;

// Take the writer before taking a snapshot. Readers and incoming IDs never wait for disk I/O.
static CONFIG_WRITER: Mutex<()> = Mutex::new(());

/// Edit and save a private copy, then publish it. The editor leaves the copy unchanged on failure.
pub fn edit_bot_config<T>(shared: &SharedBotConfig, edit: impl FnOnce(&mut DiscordBotConfig) -> T) -> T {
    let _writer = CONFIG_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let mut snapshot = shared.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let result = edit(&mut snapshot);
    let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
    if current.guild_id == snapshot.guild_id
        && current.allowed_channel_ids.first() == snapshot.allowed_channel_ids.first()
    {
        // Posts completed during the save belong to this board and will be flushed with the round.
        snapshot.status_message_ids = std::mem::take(&mut current.status_message_ids);
    }
    *current = snapshot;
    result
}

/// What the panel and the host see of the bot (the properties of `IDiscordBotService`). Never holds the token.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiscordBotStatus {
    /// The state.
    pub state: DiscordBotState,
    /// What is wrong.
    pub problem: DiscordBotProblem,
    /// The problems of the settings found by the last start or apply.
    pub issues: Vec<BotConfigIssue>,
    /// The name of the bot account (cleaned).
    pub bot_name: Option<String>,
    /// The name of the server (cleaned).
    pub guild_name: Option<String>,
    /// Gateway latency in ms, -1 when unknown.
    pub latency_ms: i32,
    /// Since when it is connected.
    pub connected_since: Option<UtcTime>,
}

/// The bot as the panel and the headless host use it (port of `IDiscordBotService`). Starting never fails: the outcome
/// is in the status.
#[async_trait]
pub trait DiscordBotService: Send + Sync {
    /// The state now.
    fn status(&self) -> DiscordBotStatus;
    /// Changes of the state, the problem or the connection details (`StateChanged`).
    fn watch_status(&self) -> watch::Receiver<DiscordBotStatus>;
    /// Starts the bot (`StartAsync`). A lost connection is ended and started anew.
    async fn start(&self, token: &CancellationToken);
    /// Stops the bot (`StopAsync`): it logs out, the servers keep running.
    async fn stop(&self);
    /// The panel saved the settings: rebuild the policy and apply it without a reconnect (`ApplySettingsAsync`).
    async fn apply_settings(&self);
    /// The "check security" list (`CheckSecurityAsync`).
    async fn check_security(&self) -> Vec<BotCheckItem>;
    /// A newer Trebuchet is offered on this computer: one line in the audit channel, when one is set (new in Rust).
    fn post_trebuchet_update(&self, _version: &str, _running: &str) {}
    /// Stops and ends every background task (`DisposeAsync`). Safe to call twice.
    async fn dispose(&self);
}

/// What the bot is made of (the constructor parameters of `DiscordBotService`).
pub struct DiscordBotParts {
    /// The settings (shared with the panel).
    pub config: SharedBotConfig,
    /// The token.
    pub tokens: BotTokenStore,
    /// One bot per token (the OS layer gives a machine wide mutex).
    pub token_locks: Arc<dyn BotTokenLocks>,
    /// The audit log.
    pub audit: Arc<BotAuditLog>,
    /// The launcher.
    pub actions: Arc<dyn BotActions>,
    /// The versions of the mods, when the launcher reports them.
    pub mod_updates: Option<Arc<dyn BotModUpdates>>,
    /// Discord.
    pub connector: Arc<dyn DiscordConnector>,
    /// The three webhooks and the files next to the token; `None`: no webhooks.
    pub webhooks: Option<BotWebhooks>,
    /// Sends webhook messages; `None`: the real HTTPS client.
    pub webhook_client: Option<Arc<dyn BotWebhookClient>>,
    /// Fetches the picture of the bot account; `None`: the real HTTPS source.
    pub avatar_source: Option<Arc<dyn BotAvatarSource>>,
    /// The clock; `None`: the real time.
    pub clock: Option<Clock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadyOutcome {
    Verified,
    GuildMissing,
}

/// One connection: its client, the token lock and what it has seen. A new start makes a new one.
struct Session {
    client: Arc<dyn DiscordSession>,
    token_lock: Mutex<Option<BotLockGuard>>,
    guild_id: u64,
    cancel: CancellationToken,
    ready: watch::Sender<Option<ReadyOutcome>>,
    wake: Notify,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    verified: AtomicBool,
    commands_registered: AtomicBool,
    last_command_attempt: Mutex<Option<Instant>>,
    force_refresh: AtomicBool,
}

struct ConnectionState {
    session: Option<Arc<Session>>,
    status: DiscordBotStatus,
    start_cancel: Option<CancellationToken>,
    disposed: bool,
}

/// The settings as the handler and the board read them (port of the `IBotSettings` part of `DiscordBotService`).
struct SettingsCore {
    config: SharedBotConfig,
    status_dirty: Arc<AtomicBool>,
    view: Mutex<(Option<Arc<BotPolicy>>, Vec<BotConfigIssue>, u64)>,
    bot: Mutex<Weak<Inner>>,
}

impl SettingsCore {
    /// Also wait for any earlier write, even if it already took the dirty flag.
    async fn save_status(&self) {
        let config = self.config.clone();
        let dirty = self.status_dirty.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _writer = CONFIG_WRITER.lock().unwrap_or_else(|e| e.into_inner());
            let snapshot = {
                let config = config.lock().unwrap_or_else(|e| e.into_inner());
                if !dirty.swap(false, Ordering::SeqCst) {
                    return;
                }
                config.clone()
            };
            if let Err(error) = snapshot.save() {
                dirty.store(true, Ordering::SeqCst);
                tracing::warn!(
                    "Discord bot: the status messages could not be saved: {}",
                    clean_line(&error.to_string())
                );
            }
        })
        .await;
        if let Err(error) = result {
            self.status_dirty.store(true, Ordering::SeqCst);
            tracing::error!("Discord bot: the settings writer failed: {error}");
        }
    }

    /// A new policy from the settings as they are now (`RebuildPolicy`).
    fn rebuild(&self) -> (bool, Vec<BotConfigIssue>) {
        let (result, admin) = {
            let config = self.config.lock().unwrap_or_else(|e| e.into_inner());
            let result = BotPolicy::create(Some(&config));
            let first = config.allowed_channel_ids.first().copied().unwrap_or(0);
            (result, if bot_id::is_valid(first) { first } else { 0 })
        };
        let valid = result.is_valid();
        let issues = result.issues.clone();
        if let Ok(mut view) = self.view.lock() {
            *view = (result.policy.map(Arc::new), result.issues, admin);
        }
        (valid, issues)
    }
}

#[async_trait]
impl BotSettings for SettingsCore {
    fn policy(&self) -> Option<Arc<BotPolicy>> {
        self.view.lock().ok().and_then(|v| v.0.clone())
    }

    fn admin_channel_id(&self) -> u64 {
        self.view.lock().map(|v| v.2).unwrap_or(0)
    }

    async fn set_admin_channel(&self, channel_id: u64) -> Result<(), BotError> {
        if !bot_id::is_valid(channel_id) {
            return Err(BotError::new("Not a Discord channel ID"));
        }
        let config = self.config.clone();
        let (previous_channel, previous_messages) = tokio::task::spawn_blocking(move || {
            edit_bot_config(&config, |config| {
                let old_channels = config.allowed_channel_ids.clone();
                let old_messages = config.status_message_ids.clone();
                config.set_admin_channel(channel_id).map_err(|e| BotError::new(e.to_string()))?;
                if let Err(error) = config.save() {
                    // All or nothing: the old settings stay.
                    config.allowed_channel_ids = old_channels;
                    config.status_message_ids = old_messages;
                    tracing::error!(
                        "Discord bot: the admin channel could not be saved: {}",
                        clean_line(&error.to_string())
                    );
                    return Err(BotError::new("The settings of the Discord bot could not be saved."));
                }
                Ok((old_channels.first().copied().unwrap_or(0), old_messages))
            })
        })
        .await
        .map_err(|_| BotError::new("The settings writer failed."))??;
        self.rebuild();
        let bot = self.bot.lock().ok().and_then(|b| b.upgrade());
        if let Some(bot) = bot {
            bot.board.reset();
            bot.raise();
            bot.force_and_wake();
            if previous_channel != 0 && previous_channel != channel_id {
                let retire = bot.clone();
                tokio::spawn(
                    async move { retire.retire_old_status_messages(previous_channel, previous_messages).await },
                );
            }
        }
        Ok(())
    }

    fn status_message_id(&self, instance: i32) -> u64 {
        let config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        config.status_message_ids.get(&instance).copied().unwrap_or(0)
    }

    fn set_status_message_id(&self, instance: i32, message_id: u64) {
        self.remember_status(None, instance, message_id);
    }

    fn set_board_message(&self, guild: u64, channel: u64, instance: i32, message_id: u64) {
        self.remember_status(Some((guild, channel)), instance, message_id);
    }

    async fn flush_status_messages(&self) {
        if self.status_dirty.load(Ordering::SeqCst) {
            self.save_status().await;
        }
    }
}

impl SettingsCore {
    fn remember_status(&self, board: Option<(u64, u64)>, instance: i32, message_id: u64) {
        let mut config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((guild, channel)) = board
            && (config.guild_id != guild || config.allowed_channel_ids.first() != Some(&channel))
        {
            return;
        }
        let known = config.status_message_ids.get(&instance).copied();
        if (message_id == 0 && known.is_none()) || (message_id != 0 && known == Some(message_id)) {
            return;
        }
        if message_id == 0 {
            config.status_message_ids.remove(&instance);
        } else {
            config.status_message_ids.insert(instance, message_id);
        }
        self.status_dirty.store(true, Ordering::SeqCst);
    }
}

/// The current session as a channel transport and a bot account (the `SocketChannelTransport` and
/// `DiscordNetAccountClient` that look at `CurrentSession`).
struct CurrentSession(Weak<Inner>);

impl CurrentSession {
    fn client(&self) -> Option<Arc<dyn DiscordSession>> {
        self.0.upgrade().and_then(|bot| bot.current()).map(|s| s.client.clone())
    }
}

#[async_trait]
impl ChannelTransport for CurrentSession {
    fn guild_of(&self, channel_id: u64) -> Result<Option<u64>, BotError> {
        match self.client() {
            Some(client) => client.guild_of(channel_id),
            None => Ok(None),
        }
    }

    async fn send(&self, channel_id: u64, message: &OutgoingMessage) -> Result<u64, BotError> {
        let client = self.client().ok_or_else(|| BotError::new("The bot is not connected."))?;
        client.send(channel_id, message).await
    }

    async fn modify(&self, channel_id: u64, message_id: u64, message: &OutgoingMessage) -> Result<bool, BotError> {
        let client = self.client().ok_or_else(|| BotError::new("The bot is not connected."))?;
        client.modify(channel_id, message_id, message).await
    }
}

#[async_trait]
impl BotAccountClient for CurrentSession {
    fn user_id(&self) -> u64 {
        self.client().map_or(0, |c| c.user_id())
    }

    fn username(&self) -> Option<String> {
        self.client().and_then(|c| c.username())
    }

    async fn set_username(&self, name: &str, token: &CancellationToken) -> Result<(), BotError> {
        let client = self.client().ok_or_else(|| BotError::new("The bot is not connected."))?;
        client.set_username(name, token).await
    }

    async fn set_avatar(&self, image: &BotAvatarImage, token: &CancellationToken) -> Result<(), BotError> {
        let client = self.client().ok_or_else(|| BotError::new("The bot is not connected."))?;
        client.set_avatar(image, token).await
    }
}

struct Inner {
    me: Weak<Inner>,
    settings: Arc<SettingsCore>,
    tokens: BotTokenStore,
    token_locks: Arc<dyn BotTokenLocks>,
    audit: Arc<BotAuditLog>,
    actions: Arc<dyn BotActions>,
    connector: Arc<dyn DiscordConnector>,
    channel: Arc<GuardedChannelClient>,
    handler: BotInteractionHandler,
    board: BotStatusBoard,
    feed: Arc<BotAuditChannelFeed>,
    community: Arc<BotCommunityLog>,
    mod_updates: Option<Arc<BotModUpdateLog>>,
    identity: BotAccountIdentity,
    lifecycle: tokio::sync::Mutex<()>,
    in_flight: Arc<Semaphore>,
    state: Mutex<ConnectionState>,
    status: watch::Sender<DiscordBotStatus>,
    listener: Mutex<Option<JoinHandle<()>>>,
}

/// The Discord bot (port of `DiscordBotService`).
pub struct DiscordBot {
    inner: Arc<Inner>,
}

fn webhook_source(store: Option<&crate::secrets::BotWebhookStore>, name: &str) -> WebhookSource {
    match store {
        Some(store) => store.as_source(name),
        None => Arc::new(|| None),
    }
}

impl DiscordBot {
    /// The bot, stopped. Starts its background tasks (audit feed, community log, mod update log): call it inside a
    /// Tokio runtime.
    pub fn new(parts: DiscordBotParts) -> Self {
        let clock = parts.clock.unwrap_or_else(crate::util::system_clock);
        let webhook_client: Arc<dyn BotWebhookClient> = match parts.webhook_client {
            Some(client) => client,
            None => match HttpBotWebhookClient::new() {
                Ok(client) => Arc::new(client),
                Err(error) => {
                    tracing::error!("Discord bot: no webhook client: {error}");
                    Arc::new(NoWebhooks)
                }
            },
        };
        let avatar_source: Arc<dyn BotAvatarSource> = match parts.avatar_source {
            Some(source) => source,
            None => match HttpBotAvatarSource::new() {
                Ok(source) => Arc::new(source),
                Err(error) => {
                    tracing::error!("Discord bot: no avatar source: {error}");
                    Arc::new(NoAvatars)
                }
            },
        };
        let inner = Arc::new_cyclic(|me: &Weak<Inner>| {
            let settings = Arc::new(SettingsCore {
                config: parts.config.clone(),
                status_dirty: Arc::new(AtomicBool::new(false)),
                view: Mutex::new((None, Vec::new(), 0)),
                bot: Mutex::new(me.clone()),
            });
            let policy_settings = settings.clone();
            let policy: PolicySource = Arc::new(move || policy_settings.policy());
            let current = Arc::new(CurrentSession(me.clone()));
            let guild_bot = me.clone();
            let channel = Arc::new(GuardedChannelClient::new(
                current.clone(),
                Arc::new(move || guild_bot.upgrade().map_or(0, |bot| bot.verified_guild_id())),
            ));
            let names_bot = me.clone();
            let feed = BotAuditChannelFeed::new(
                parts.audit.clone(),
                channel.clone(),
                policy.clone(),
                Arc::new(move |instance| names_bot.upgrade().and_then(|bot| bot.board.name_of(instance))),
                Some(webhook_client.clone()),
                Some(webhook_source(parts.webhooks.as_ref().map(|w| &w.audit), "audit")),
                AUDIT_SPACING,
            );
            let community = BotCommunityLog::new(
                parts.actions.clone(),
                webhook_client.clone(),
                webhook_source(parts.webhooks.as_ref().map(|w| &w.community), "community"),
                policy.clone(),
                clock.clone(),
                COMMUNITY_SPACING,
            );
            let mod_updates = parts.mod_updates.map(|updates| {
                // Like the community log it speaks while the bot runs (a stopped bot is silent), without needing Discord.
                let running_bot = me.clone();
                let running_policy = policy.clone();
                let store = BotModUpdateStore::new(parts.webhooks.as_ref().map(|w| w.paths.mod_versions.clone()));
                BotModUpdateLog::new(
                    updates,
                    webhook_client.clone(),
                    webhook_source(parts.webhooks.as_ref().map(|w| &w.mod_updates), "mod updates"),
                    Arc::new(move || {
                        let running = running_bot.upgrade().is_some_and(|bot| {
                            !matches!(bot.snapshot().state, DiscordBotState::Stopped | DiscordBotState::Stopping)
                        });
                        if running { running_policy() } else { None }
                    }),
                    store,
                    clock.clone(),
                    COMMUNITY_SPACING,
                )
            });
            let after_bot = me.clone();
            let handler = BotInteractionHandler::new(
                parts.actions.clone(),
                Arc::new(BotGuard::new(Some(clock.clone()))),
                Arc::new(BotPendingActions::new()),
                parts.audit.clone(),
                settings.clone(),
                clock.clone(),
            );
            // An action (or the channel command) changed something: show it soon. Refused requests do not wake the loop.
            handler.set_after_action(Some(Arc::new(move || {
                if let Some(bot) = after_bot.upgrade() {
                    bot.wake();
                }
            })));
            let notes_feed = feed.clone();
            let board = BotStatusBoard::new(
                parts.actions.clone(),
                channel.clone(),
                settings.clone(),
                clock.clone(),
                BoardTimings::default(),
                Some(Arc::new(move |status, before| notes_feed.post_state_change(status, before))),
            );
            let identity_store = parts.webhooks.as_ref().map(|w| BotAccountIdentityStore::new(&w.paths.identity));
            let identity = BotAccountIdentity::new(current, avatar_source, identity_store, clock.clone());
            Inner {
                me: me.clone(),
                settings,
                tokens: parts.tokens,
                token_locks: parts.token_locks,
                audit: parts.audit,
                actions: parts.actions,
                connector: parts.connector,
                channel,
                handler,
                board,
                feed,
                community,
                mod_updates,
                identity,
                lifecycle: tokio::sync::Mutex::new(()),
                in_flight: Arc::new(Semaphore::new(MAX_INTERACTIONS_IN_FLIGHT)),
                state: Mutex::new(ConnectionState {
                    session: None,
                    status: DiscordBotStatus { latency_ms: -1, ..Default::default() },
                    start_cancel: None,
                    disposed: false,
                }),
                status: watch::channel(DiscordBotStatus { latency_ms: -1, ..Default::default() }).0,
                listener: Mutex::new(None),
            }
        });
        inner.settings.rebuild();
        inner.feed.start();
        inner.community.start();
        if let Some(log) = &inner.mod_updates {
            log.start();
        }
        // A server started, went online, is stopping, stopped or crashed: look at it now.
        let mut changes = inner.actions.subscribe_status_changes();
        let weak = Arc::downgrade(&inner);
        let listener = tokio::spawn(async move {
            // Ends when the launcher's channel closes or the bot is gone; a lagging receiver only means "look now".
            while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) = changes.recv().await {
                match weak.upgrade() {
                    Some(bot) => bot.wake(),
                    None => break,
                }
            }
        });
        if let Ok(mut slot) = inner.listener.lock() {
            *slot = Some(listener);
        }
        Self { inner }
    }

    /// The current policy, `None` when the settings are not valid.
    pub fn policy(&self) -> Option<Arc<BotPolicy>> {
        self.inner.settings.policy()
    }

    /// The first admin channel, 0 when the bot answers everywhere.
    pub fn admin_channel_id(&self) -> u64 {
        self.inner.settings.admin_channel_id()
    }

    #[cfg(test)]
    pub(crate) fn settings_for_tests(&self) -> Arc<dyn BotSettings> {
        self.inner.settings.clone()
    }

    /// The audit log of the bot.
    pub fn audit(&self) -> &Arc<BotAuditLog> {
        &self.inner.audit
    }
}

#[async_trait]
impl DiscordBotService for DiscordBot {
    fn status(&self) -> DiscordBotStatus {
        self.inner.snapshot()
    }

    fn watch_status(&self) -> watch::Receiver<DiscordBotStatus> {
        self.inner.status.subscribe()
    }

    async fn start(&self, token: &CancellationToken) {
        self.inner.start(token).await;
    }

    async fn stop(&self) {
        self.inner.stop().await;
    }

    async fn apply_settings(&self) {
        self.inner.apply_settings().await;
    }

    async fn check_security(&self) -> Vec<BotCheckItem> {
        self.inner.check_security()
    }

    fn post_trebuchet_update(&self, version: &str, running: &str) {
        self.inner.feed.post_trebuchet_update(version, running);
    }

    async fn dispose(&self) {
        {
            let Ok(mut state) = self.inner.state.lock() else { return };
            if state.disposed {
                return;
            }
            state.disposed = true;
        }
        if let Some(listener) = self.inner.listener.lock().ok().and_then(|mut l| l.take()) {
            listener.abort();
        }
        self.inner.settings.save_status().await;
        self.inner.stop().await;
        self.inner.settings.save_status().await;
        self.inner.feed.dispose();
        self.inner.community.dispose();
        if let Some(log) = &self.inner.mod_updates {
            log.dispose();
        }
    }
}

impl Inner {
    fn snapshot(&self) -> DiscordBotStatus {
        self.state.lock().map(|s| s.status.clone()).unwrap_or_default()
    }

    fn current(&self) -> Option<Arc<Session>> {
        self.state.lock().ok().and_then(|s| s.session.clone())
    }

    fn is_current(&self, session: &Arc<Session>) -> bool {
        self.current().is_some_and(|c| Arc::ptr_eq(&c, session))
    }

    // The server the bot works for right now: only once the connection has seen it.
    fn verified_guild_id(&self) -> u64 {
        self.current().filter(|s| s.verified.load(Ordering::SeqCst)).map_or(0, |s| s.guild_id)
    }

    fn wake(&self) {
        if let Some(session) = self.current() {
            session.wake.notify_one();
        }
    }

    fn force_and_wake(&self) {
        if let Some(session) = self.current() {
            session.force_refresh.store(true, Ordering::SeqCst);
            session.wake.notify_one();
        }
    }

    fn raise(&self) {
        let status = self.snapshot();
        self.status.send_replace(status);
    }

    // ---- start and stop

    async fn start(&self, token: &CancellationToken) {
        let _lifecycle = tokio::select! {
            guard = self.lifecycle.lock() => guard,
            () = token.cancelled() => return,
        };
        let (disposed, existing) = match self.state.lock() {
            Ok(state) => (state.disposed, state.session.clone()),
            Err(_) => return,
        };
        if disposed {
            return;
        }
        if let Some(existing) = existing {
            // Connected or still connecting: nothing to start. A connection that was lost is ended and started anew.
            if self.snapshot().state != DiscordBotState::Error {
                return;
            }
            self.tear_down(&existing).await;
        }
        let start_cancel = token.child_token();
        if let Ok(mut state) = self.state.lock() {
            state.start_cancel = Some(start_cancel.clone());
        }
        self.apply(None, BotConnectionEvent::Starting);
        self.start_core(&start_cancel).await;
        if let Ok(mut state) = self.state.lock() {
            state.start_cancel = None;
        }
    }

    async fn start_core(&self, cancel: &CancellationToken) {
        // 1. Settings: nothing starts without a policy.
        let (valid, issues) = self.settings.rebuild();
        self.set_issues(issues.clone());
        if !valid {
            let kinds: Vec<String> = issues.iter().map(|i| i.kind.to_string()).collect();
            tracing::warn!("Discord bot: not started, the settings are not valid ({})", kinds.join(", "));
            self.apply(None, BotConnectionEvent::SettingsInvalid);
            return;
        }
        let Some(guild_id) = self.settings.policy().map(|p| p.guild_id) else { return };

        // 2. The token.
        let Some(secret) = self.tokens.load() else {
            self.apply(None, BotConnectionEvent::TokenMissing);
            return;
        };

        // 3. One bot per token.
        let Some(lock) = self.token_locks.try_acquire(&token_lock_name(&secret)) else {
            tracing::warn!("Discord bot: not started, another Trebuchet already runs a bot with this token");
            self.apply(None, BotConnectionEvent::TokenBusy);
            return;
        };

        // 4. Login (REST): a wrong token ends here.
        let login = tokio::select! {
            result = tokio::time::timeout(LOGIN_TIMEOUT, self.connector.login(&secret)) => match result {
                Ok(result) => result,
                Err(_) => Err(LoginFailure::Unreachable("no answer in time".into())),
            },
            () = cancel.cancelled() => {
                drop(lock);
                self.apply(None, BotConnectionEvent::Stopped);
                return;
            }
        };
        let client = match login {
            Ok(client) => client,
            Err(failure) => {
                drop(lock);
                tracing::warn!("Discord bot: login failed: {}", clean_line(&failure.to_string()));
                self.apply(
                    None,
                    match failure {
                        LoginFailure::Rejected(_) => BotConnectionEvent::LoginRejected,
                        LoginFailure::Unreachable(_) => BotConnectionEvent::LoginUnreachable,
                        LoginFailure::Other(_) => BotConnectionEvent::Failed,
                    },
                );
                return;
            }
        };
        let session = Arc::new(Session {
            client,
            token_lock: Mutex::new(Some(lock)),
            guild_id,
            cancel: CancellationToken::new(),
            ready: watch::channel(None).0,
            wake: Notify::new(),
            tasks: Mutex::new(Vec::new()),
            verified: AtomicBool::new(false),
            commands_registered: AtomicBool::new(false),
            last_command_attempt: Mutex::new(None),
            force_refresh: AtomicBool::new(true),
        });
        if let Ok(mut state) = self.state.lock() {
            state.session = Some(session.clone());
        }

        // 5. Gateway. It reconnects by itself from here on.
        let events = match session.client.start().await {
            Ok(events) => events,
            Err(error) => {
                tracing::error!("Discord bot: start failed: {}", clean_line(&error.0));
                self.tear_down(&session).await;
                self.apply(None, BotConnectionEvent::Failed);
                return;
            }
        };
        let me = self.me.clone();
        let event_session = session.clone();
        let event_task = tokio::spawn(async move { Inner::event_loop(me, event_session, events).await });
        let me = self.me.clone();
        let loop_session = session.clone();
        let refresh_task = tokio::spawn(async move { Inner::refresh_loop(me, loop_session).await });
        if let Ok(mut tasks) = session.tasks.lock() {
            tasks.push(event_task);
            tasks.push(refresh_task);
        }

        let mut ready = session.ready.subscribe();
        let wait_ready = async move { ready.wait_for(Option::is_some).await.ok().and_then(|value| *value) };
        let outcome = tokio::select! {
            result = tokio::time::timeout(CONNECT_DEADLINE, wait_ready) => result.ok().flatten(),
            () = cancel.cancelled() => {
                self.tear_down(&session).await;
                self.apply(None, BotConnectionEvent::Stopped);
                return;
            }
        };
        match outcome {
            None => {
                // Not connected in time: say so, the gateway keeps trying and a later ready still connects.
                tracing::warn!("Discord bot: not connected within {} s, still trying", CONNECT_DEADLINE.as_secs());
                self.apply(None, BotConnectionEvent::ConnectDeadline);
            }
            Some(ReadyOutcome::GuildMissing) => {
                self.tear_down(&session).await;
                self.apply(None, BotConnectionEvent::GuildMissing);
            }
            Some(ReadyOutcome::Verified) => {}
        }
    }

    async fn stop(&self) {
        // A start that waits for Discord gives up at once.
        let starting = self.state.lock().ok().and_then(|s| s.start_cancel.clone());
        if let Some(starting) = starting {
            starting.cancel();
        }
        let _lifecycle = self.lifecycle.lock().await;
        if let Some(session) = self.current() {
            self.apply(None, BotConnectionEvent::Stopping);
            self.tear_down(&session).await;
        }
        self.apply(None, BotConnectionEvent::Stopped);
    }

    /// Ends a connection that must not go on (the server is missing): fail closed.
    async fn fail_closed(&self, session: &Arc<Session>, reason: BotConnectionEvent) {
        let _lifecycle = self.lifecycle.lock().await;
        if !self.is_current(session) {
            return;
        }
        self.tear_down(session).await;
        self.apply(None, reason);
    }

    /// Disconnects, frees the token for other programs and forgets the connection. The state is set by the caller.
    async fn tear_down(&self, session: &Arc<Session>) {
        if let Ok(mut state) = self.state.lock() {
            if state.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, session)) {
                state.session = None;
            }
            state.status.bot_name = None;
            state.status.guild_name = None;
            state.status.latency_ms = -1;
            state.status.connected_since = None;
        }
        session.verified.store(false, Ordering::SeqCst);
        session.cancel.cancel();
        self.settings.save_status().await;
        let tasks: Vec<JoinHandle<()>> = session.tasks.lock().map(|mut t| t.drain(..).collect()).unwrap_or_default();
        for task in tasks {
            if tokio::time::timeout(Duration::from_secs(5), task).await.is_err() {
                tracing::debug!("Discord bot: a task of the connection did not end in time");
            }
        }
        self.settings.save_status().await;
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, session.client.stop()).await.is_err() {
            tracing::debug!("Discord bot: stop did not end in time");
        }
        // Only now another Trebuchet may use the token.
        if let Ok(mut lock) = session.token_lock.lock() {
            lock.take();
        }
    }

    // ---- gateway events

    async fn event_loop(
        me: Weak<Inner>,
        session: Arc<Session>,
        mut events: tokio::sync::mpsc::UnboundedReceiver<GatewayEvent>,
    ) {
        loop {
            let event = tokio::select! {
                event = events.recv() => match event {
                    Some(event) => event,
                    None => break,
                },
                () = session.cancel.cancelled() => break,
            };
            let Some(bot) = me.upgrade() else { break };
            match event {
                GatewayEvent::Ready { guild_ids } => {
                    if bot.is_current(&session) {
                        let ready_session = session.clone();
                        tokio::spawn(async move { bot.on_ready(ready_session, guild_ids).await });
                    }
                }
                GatewayEvent::Connected => bot.apply(Some(&session), BotConnectionEvent::GatewayConnected),
                GatewayEvent::Disconnected(reason) => {
                    if bot.is_current(&session) {
                        tracing::warn!("Discord bot: disconnected: {}", clean_line(&reason));
                    }
                    bot.apply(Some(&session), BotConnectionEvent::GatewayDisconnected);
                }
                GatewayEvent::Latency(latency) => {
                    let changed = match bot.state.lock() {
                        Ok(mut state) => {
                            let current = state.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, &session));
                            let changed = current && state.status.latency_ms != latency;
                            if changed {
                                state.status.latency_ms = latency;
                            }
                            changed
                        }
                        Err(_) => false,
                    };
                    if changed {
                        bot.raise();
                    }
                }
                GatewayEvent::JoinedGuild { id, name } => {
                    if bot.is_current(&session) && id != session.guild_id {
                        let leave_session = session.clone();
                        tokio::spawn(async move { bot.leave_guild(&leave_session, id, Some(&name)).await });
                    }
                }
                GatewayEvent::LeftGuild { id } => {
                    if bot.is_current(&session) && id == session.guild_id {
                        tracing::warn!("Discord bot: the bot was removed from its server");
                        let failed = session.clone();
                        tokio::spawn(async move { bot.fail_closed(&failed, BotConnectionEvent::GuildMissing).await });
                    }
                }
                GatewayEvent::Interaction(incoming) => bot.on_interaction(&session, *incoming),
                GatewayEvent::Log(level, text) => {
                    let line = clean_line(&text);
                    match level {
                        LibraryLogLevel::Error => tracing::error!("Discord: {line}"),
                        LibraryLogLevel::Warning => tracing::warn!("Discord: {line}"),
                        LibraryLogLevel::Info => tracing::info!("Discord: {line}"),
                        LibraryLogLevel::Debug => tracing::debug!("Discord: {line}"),
                    }
                }
            }
        }
    }

    async fn try_register_commands(&self, session: &Session) -> bool {
        if let Ok(mut at) = session.last_command_attempt.lock() {
            *at = Some(Instant::now());
        }
        let commands = match build_commands(&slash_commands()) {
            Ok(commands) => commands,
            Err(error) => {
                tracing::error!("Discord bot: the slash commands are not valid: {error}");
                return false;
            }
        };
        match session.client.register_commands(session.guild_id, &commands).await {
            Ok(()) => {
                session.commands_registered.store(true, Ordering::SeqCst);
                true
            }
            Err(error) => {
                tracing::error!("Discord bot: the slash commands could not be registered: {}", clean_line(&error.0));
                false
            }
        }
    }

    async fn on_ready(&self, session: Arc<Session>, guild_ids: Vec<u64>) {
        let (found, leave) = plan_guilds(session.guild_id, &guild_ids);
        if !found {
            tracing::warn!(
                "Discord bot: the configured server {} is not reachable, disconnecting (the bot is on {} other servers)",
                session.guild_id,
                guild_ids.len()
            );
            session.ready.send_replace(Some(ReadyOutcome::GuildMissing));
            let me = self.me.upgrade();
            if let Some(me) = me {
                tokio::spawn(async move { me.fail_closed(&session, BotConnectionEvent::GuildMissing).await });
            }
            return;
        }
        for id in leave {
            let name = session.client.guild_name(id);
            self.leave_guild(&session, id, name.as_deref()).await;
        }
        let commands_ok =
            session.commands_registered.load(Ordering::SeqCst) || self.try_register_commands(&session).await;
        session.verified.store(true, Ordering::SeqCst);
        if let Ok(mut state) = self.state.lock()
            && state.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, &session))
        {
            state.status.bot_name = Some(sanitize_for_log(session.client.bot_name().as_deref()));
            state.status.guild_name = Some(sanitize_for_log(session.client.guild_name(session.guild_id).as_deref()));
            state.status.latency_ms = session.client.latency_ms();
        }
        self.apply(
            Some(&session),
            if commands_ok {
                BotConnectionEvent::ReadyVerified
            } else {
                BotConnectionEvent::ReadyVerifiedCommandsFailed
            },
        );
        session.ready.send_replace(Some(ReadyOutcome::Verified));
        tracing::info!("Discord bot: connected to server {}", session.guild_id);
        self.apply_identity();
        session.force_refresh.store(true, Ordering::SeqCst);
        session.wake.notify_one();
    }

    async fn leave_guild(&self, session: &Session, guild_id: u64, name: Option<&str>) {
        if guild_id == session.guild_id {
            return;
        }
        match session.client.leave_guild(guild_id).await {
            Ok(()) => tracing::warn!(
                "Discord bot: left server {guild_id} ({}), it is not the configured server",
                sanitize_for_log(name)
            ),
            Err(error) => tracing::error!("Discord bot: could not leave server {guild_id}: {}", clean_line(&error.0)),
        }
    }

    /// The bot account takes the name and picture of the community log, in the background.
    fn apply_identity(&self) {
        let Some(policy) = self.settings.policy().filter(|p| p.bot_takes_community_identity) else { return };
        let Some(session) = self.current().filter(|s| s.verified.load(Ordering::SeqCst)) else { return };
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            let _ = me.identity.apply(&policy, &session.cancel).await;
        });
    }

    // ---- interactions

    fn on_interaction(&self, session: &Arc<Session>, incoming: IncomingInteraction) {
        if !self.is_current(session) {
            return;
        }
        let Ok(permit) = self.in_flight.clone().try_acquire_owned() else {
            tracing::warn!(
                "Discord bot: too many interactions at once, ignored one of user {}",
                incoming.captured.interaction.user_id
            );
            return;
        };
        let Some(me) = self.me.upgrade() else { return };
        let session = session.clone();
        tokio::spawn(async move {
            me.process(&session, incoming).await;
            drop(permit);
        });
    }

    async fn process(&self, session: &Arc<Session>, incoming: IncomingInteraction) {
        let IncomingInteraction { captured, transport } = incoming;
        let mut request = captured.interaction;
        let responder = Arc::new(DiscordResponder::new(transport.clone(), captured.ack));
        let watchdog = CancellationToken::new();
        if matches!(captured.ack, BotAckKind::Lazy | BotAckKind::LazyPrivate) {
            // The menu answers with the window, which has to be the first answer: when the handler is not done in time,
            // it is acknowledged here (no window is possible after that).
            let lazy = responder.clone();
            let stop = watchdog.clone();
            tokio::spawn(async move {
                tokio::select! {
                    () = tokio::time::sleep(LAZY_ACK_LIMIT) => lazy.acknowledge().await,
                    () = stop.cancelled() => {}
                }
            });
        } else if let Err(error) = transport.acknowledge(captured.ack).await {
            // 1. Discord wants an acknowledgment within three seconds. Without it nothing is done at all.
            tracing::warn!(
                "Discord bot: interaction of user {} not acknowledged, nothing done: {}",
                request.user_id,
                clean_line(&error.0)
            );
            self.audit.write(BotAuditEntry {
                time: Utc::now(),
                result: BotAuditResult::Failed,
                user_id: request.user_id,
                user_name: request.user_name.clone(),
                guild_id: request.guild_id.unwrap_or(0),
                channel_id: request.channel_id.unwrap_or(0),
                command: None,
                parameters: request.name.clone(),
                detail: "not acknowledged in time, nothing done".into(),
            });
            return;
        }
        // 2. No member object in the interaction: fetch the roles fresh (only for the configured server).
        if captured.needs_roles
            && let Some(guild_id) = request.guild_id.filter(|g| *g == session.guild_id)
        {
            request.role_ids =
                match tokio::time::timeout(ROLE_FETCH_TIMEOUT, session.client.member_roles(guild_id, request.user_id))
                    .await
                {
                    Ok(Ok(roles)) => clean_roles(Some(&roles), Some(guild_id)),
                    Ok(Err(error)) => {
                        tracing::warn!(
                            "Discord bot: could not fetch the roles of user {}: {}",
                            request.user_id,
                            clean_line(&error.0)
                        );
                        Vec::new()
                    }
                    Err(_) => {
                        tracing::warn!(
                            "Discord bot: could not fetch the roles of user {}: no answer in time",
                            request.user_id
                        );
                        Vec::new()
                    }
                };
        }
        // 3. Everything else is the handler's: gate, questions, action, audit, answer.
        self.handler.handle(&request, responder.as_ref(), &session.cancel).await;
        watchdog.cancel();
        responder.finish().await;
    }

    // ---- status messages

    async fn refresh_loop(me: Weak<Inner>, session: Arc<Session>) {
        let token = session.cancel.clone();
        while !token.is_cancelled() {
            let Some(bot) = me.upgrade() else { break };
            let mut wait = REFRESH_INTERVAL;
            let verified = session.verified.load(Ordering::SeqCst);
            let connected = bot.snapshot().state == DiscordBotState::Connected;
            // The commands could not be registered at ready: try again every minute.
            let due = session
                .last_command_attempt
                .lock()
                .ok()
                .and_then(|a| *a)
                .is_none_or(|at| at.elapsed() > COMMAND_RETRY_INTERVAL);
            if verified
                && connected
                && !session.commands_registered.load(Ordering::SeqCst)
                && due
                && bot.try_register_commands(&session).await
            {
                bot.apply(Some(&session), BotConnectionEvent::ReadyVerified);
            }
            if verified && connected {
                // The status messages and the community log look at the same moments, side by side.
                let force = session.force_refresh.swap(false, Ordering::SeqCst);
                let (board, community) = tokio::join!(bot.board.refresh(&token, force), bot.community.refresh(&token));
                wait = to_std(board.min(community)).max(Duration::from_secs(1));
            }
            if verified && !session.commands_registered.load(Ordering::SeqCst) {
                wait = wait.min(COMMAND_RETRY_INTERVAL);
            }
            drop(bot);
            tokio::select! {
                () = session.wake.notified() => {}
                () = tokio::time::sleep(wait) => {}
                () = token.cancelled() => break,
            }
        }
    }

    /// The status messages of the old admin channel would keep their buttons: they are replaced by a note without buttons.
    async fn retire_old_status_messages(&self, channel_id: u64, messages: BTreeMap<i32, u64>) {
        let language = self.settings.policy().map(|p| p.language.clone());
        let texts = BotTexts::for_language(language.as_deref());
        let note = BotStatusMessage::note(texts.moved_title, texts.updated_footer, None);
        let mut ids: Vec<u64> = messages.into_values().filter(|id| *id != 0).collect();
        ids.dedup();
        for id in ids {
            self.channel.edit_status(channel_id, id, &note).await;
        }
    }

    // ---- settings

    async fn apply_settings(&self) {
        let old_channel = self.settings.admin_channel_id();
        let (_, issues) = self.settings.rebuild();
        self.set_issues(issues);
        let session = self.current();
        self.apply(None, BotConnectionEvent::SettingsApplied);
        self.raise();
        let configured = self.settings.config.lock().map(|c| c.guild_id).unwrap_or(0);
        if let Some(session) = &session
            && configured != session.guild_id
        {
            // Another server needs a new connection: its commands, its check, leaving the old one.
            tracing::info!("Discord bot: the server changed, reconnecting");
            self.forget_status_messages_of_old_guild().await;
            if let Some(me) = self.me.upgrade() {
                tokio::spawn(async move {
                    me.stop().await;
                    me.start(&CancellationToken::new()).await;
                });
            }
            return;
        }
        if self.settings.admin_channel_id() != old_channel {
            self.board.reset();
        }
        self.apply_identity();
        self.force_and_wake();
    }

    /// The status messages belong to the old server; the admin channel stays (empty would mean every channel).
    async fn forget_status_messages_of_old_guild(&self) {
        if let Ok(mut config) = self.settings.config.lock() {
            config.status_message_ids.clear();
            self.settings.status_dirty.store(true, Ordering::SeqCst);
        }
        self.settings.save_status().await;
        self.settings.rebuild();
    }

    fn set_issues(&self, issues: Vec<BotConfigIssue>) {
        if let Ok(mut state) = self.state.lock() {
            state.status.issues = issues;
        }
    }

    // ---- security check

    fn check_security(&self) -> Vec<BotCheckItem> {
        let stored = self.tokens.has_token();
        let readable = self.tokens.load().is_some();
        let (issues, guild_id, roles, admin) = {
            let Ok(config) = self.settings.config.lock() else {
                return vec![BotCheckItem::new(BotCheckKind::Connection, BotCheckStatus::Error, "check failed")];
            };
            let policy = BotPolicy::create(Some(&config));
            (
                policy.issues,
                config.guild_id,
                config.allowed_role_ids.clone(),
                config.allowed_channel_ids.first().copied().unwrap_or(0),
            )
        };
        let session = self.current();
        let connected = session.as_ref().is_some_and(|s| s.verified.load(Ordering::SeqCst))
            && self.snapshot().state == DiscordBotState::Connected;
        let live = if connected { session.and_then(|s| s.client.snapshot(guild_id, admin)) } else { None };
        build_security_checks(&BotSecurityInput {
            token_stored: stored,
            token_readable: readable,
            issues,
            guild_id,
            role_ids: roles,
            admin_channel_id: admin,
            connected,
            live,
        })
    }

    // ---- state

    /// Applies an event to the state (`Apply`). `session`: gateway news only count for the current connection.
    fn apply(&self, session: Option<&Arc<Session>>, event: BotConnectionEvent) {
        let valid = self.settings.policy().is_some();
        let (changed, state, problem) = {
            let Ok(mut current) = self.state.lock() else { return };
            if let Some(session) = session
                && !current.session.as_ref().is_some_and(|s| Arc::ptr_eq(s, session))
            {
                return;
            }
            let verified = current.session.as_ref().is_some_and(|s| s.verified.load(Ordering::SeqCst));
            let (state, mut problem) = next_state(current.status.state, current.status.problem, event, verified, valid);
            // Connected without the slash commands stays a problem, also after a lost connection and resume.
            if state == DiscordBotState::Connected
                && problem == DiscordBotProblem::None
                && current
                    .session
                    .as_ref()
                    .is_some_and(|s| s.verified.load(Ordering::SeqCst) && !s.commands_registered.load(Ordering::SeqCst))
            {
                problem = DiscordBotProblem::CommandsNotRegistered;
            }
            let changed = state != current.status.state || problem != current.status.problem;
            if state == DiscordBotState::Connected && current.status.state != DiscordBotState::Connected {
                current.status.connected_since = Some(Utc::now());
            }
            if state != DiscordBotState::Connected {
                current.status.connected_since = None;
            }
            current.status.state = state;
            current.status.problem = problem;
            (changed, state, problem)
        };
        if changed {
            // The audit channel hears of it: connected again, or what is wrong.
            if state == DiscordBotState::Connected && problem == DiscordBotProblem::None {
                self.feed.post_connected();
            } else if state == DiscordBotState::Error {
                self.feed.post_problem(problem);
            }
        }
        self.raise();
    }
}

struct NoWebhooks;

#[async_trait]
impl BotWebhookClient for NoWebhooks {
    async fn send(
        &self,
        _: &str,
        _: &crate::webhook::BotWebhookMessage,
        _: u64,
        _: &CancellationToken,
    ) -> Result<(), crate::webhook::BotWebhookError> {
        Err(crate::webhook::BotWebhookError::Failed("no webhook client".into()))
    }
}

struct NoAvatars;

#[async_trait]
impl BotAvatarSource for NoAvatars {
    async fn fetch(&self, _: &str, _: &CancellationToken) -> Result<BotAvatarImage, crate::identity::BotAccountError> {
        Err(crate::identity::BotAccountError::Failed("no avatar source".into()))
    }
}
