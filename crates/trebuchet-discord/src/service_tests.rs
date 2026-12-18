//! The service without Discord (port of the service part of `DiscordNetLayerChecks.cs` and of `CrashBotChecks.cs`): fail
//! closed, the start and its problems, ready, leaving other servers, interactions, settings without a reconnect, the end.

use crate::actions::BotActions;
use crate::audit::BotAuditLog;
use crate::channel::ChannelTransport;
use crate::command_registry::CommandDefinition;
use crate::config::DiscordBotConfig;
use crate::connection::{BotCheckKind, BotCheckStatus, DiscordBotProblem, DiscordBotState};
use crate::fakes::FakeActions;
use crate::identity::{BotAccountClient, BotAvatarImage};
use crate::interaction::{BotError, BotInteractionKind, BotRawOption, BotRawUser, BotRawValue, capture_slash};
use crate::policy::tests::{CHANNEL, GUILD, OPERATOR, ROLE, STRANGER, SUPER_ADMIN};
use crate::render::OutgoingMessage;
use crate::responder::tests::FakeInteractionTransport;
use crate::secrets::{BotTokenLocks, BotTokenStore, ProcessTokenLocks};
use crate::security::{BotChannelAccess, BotGuildSnapshot};
use crate::service::{DiscordBot, DiscordBotParts, DiscordBotService, SharedBotConfig};
use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use crate::token::tests::sample_token;
use crate::token::token_lock_name;
use crate::transport::{DiscordConnector, DiscordSession, GatewayEvent, IncomingInteraction, LoginFailure};
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const OTHER_GUILD: u64 = 100_000_000_000_000_009;

#[derive(Default)]
struct FakeSession {
    events: Mutex<Option<mpsc::UnboundedSender<GatewayEvent>>>,
    left: Mutex<Vec<u64>>,
    registered: Mutex<Vec<Vec<CommandDefinition>>>,
    register_fails: AtomicBool,
    stopped: AtomicBool,
    sent: Mutex<Vec<(u64, OutgoingMessage)>>,
    next: AtomicU64,
    roles_fetched: AtomicUsize,
}

impl FakeSession {
    fn send(&self, event: GatewayEvent) {
        if let Some(sender) = self.events.lock().unwrap().as_ref() {
            let _ = sender.send(event);
        }
    }
}

#[async_trait]
impl ChannelTransport for FakeSession {
    fn guild_of(&self, channel_id: u64) -> Result<Option<u64>, BotError> {
        Ok((channel_id == CHANNEL).then_some(GUILD))
    }

    async fn send(&self, channel_id: u64, message: &OutgoingMessage) -> Result<u64, BotError> {
        self.sent.lock().unwrap().push((channel_id, message.clone()));
        Ok(800_000_000_000_000_000 + self.next.fetch_add(1, Ordering::SeqCst))
    }

    async fn modify(&self, _: u64, _: u64, _: &OutgoingMessage) -> Result<bool, BotError> {
        Ok(true)
    }
}

#[async_trait]
impl BotAccountClient for FakeSession {
    fn user_id(&self) -> u64 {
        900_000_000_000_000_009
    }

    fn username(&self) -> Option<String> {
        Some("Trebuchet".into())
    }

    async fn set_username(&self, _: &str, _: &CancellationToken) -> Result<(), BotError> {
        Ok(())
    }

    async fn set_avatar(&self, _: &BotAvatarImage, _: &CancellationToken) -> Result<(), BotError> {
        Ok(())
    }
}

#[async_trait]
impl DiscordSession for FakeSession {
    async fn start(&self) -> Result<mpsc::UnboundedReceiver<GatewayEvent>, BotError> {
        let (sender, receiver) = mpsc::unbounded_channel();
        *self.events.lock().unwrap() = Some(sender);
        Ok(receiver)
    }

    async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.events.lock().unwrap().take();
    }

    fn guild_name(&self, guild_id: u64) -> Option<String> {
        (guild_id == GUILD).then(|| "Exiles\nServer".to_string())
    }

    fn bot_name(&self) -> Option<String> {
        Some("Trebuchet".into())
    }

    fn latency_ms(&self) -> i32 {
        42
    }

    async fn leave_guild(&self, guild_id: u64) -> Result<(), BotError> {
        self.left.lock().unwrap().push(guild_id);
        Ok(())
    }

    async fn register_commands(&self, _: u64, commands: &[CommandDefinition]) -> Result<(), BotError> {
        if self.register_fails.load(Ordering::SeqCst) {
            return Err(BotError::new("Missing Access"));
        }
        self.registered.lock().unwrap().push(commands.to_vec());
        Ok(())
    }

    async fn member_roles(&self, _: u64, _: u64) -> Result<Vec<u64>, BotError> {
        self.roles_fetched.fetch_add(1, Ordering::SeqCst);
        Ok(vec![ROLE, GUILD])
    }

    fn snapshot(&self, guild_id: u64, _: u64) -> Option<BotGuildSnapshot> {
        Some(BotGuildSnapshot {
            guild_id,
            guild_name: "Exiles".into(),
            role_ids: [GUILD, ROLE].into_iter().collect(),
            other_guild_ids: vec![],
            bot_is_administrator: Some(false),
            admin_channel: Some(BotChannelAccess {
                exists: true,
                in_guild: true,
                can_view: true,
                can_send: true,
                can_embed: true,
            }),
            latency_ms: 42,
        })
    }
}

#[derive(Default)]
struct FakeConnector {
    session: Mutex<Option<Arc<FakeSession>>>,
    failure: Mutex<Option<LoginFailure>>,
    logins: AtomicUsize,
}

#[async_trait]
impl DiscordConnector for FakeConnector {
    async fn login(&self, _: &str) -> Result<Arc<dyn DiscordSession>, LoginFailure> {
        self.logins.fetch_add(1, Ordering::SeqCst);
        if let Some(failure) = self.failure.lock().unwrap().clone() {
            return Err(failure);
        }
        let session = Arc::new(FakeSession::default());
        *self.session.lock().unwrap() = Some(session.clone());
        Ok(session)
    }
}

struct Rig {
    bot: Arc<DiscordBot>,
    connector: Arc<FakeConnector>,
    config: SharedBotConfig,
    token: String,
    _folder: tempfile::TempDir,
}

fn valid_config(path: std::path::PathBuf) -> DiscordBotConfig {
    let mut config = DiscordBotConfig::create(path);
    config.guild_id = GUILD;
    config.super_admin_user_id = SUPER_ADMIN;
    config.add_user(OPERATOR);
    config.add_role(ROLE);
    config.set_admin_channel(CHANNEL).unwrap();
    config
}

fn rig(change: impl FnOnce(&mut DiscordBotConfig), with_token: bool) -> Rig {
    let folder = tempfile::tempdir().unwrap();
    let mut config = valid_config(folder.path().join("discord-bot.legacy.json"));
    change(&mut config);
    let config = Arc::new(Mutex::new(config));
    let token = sample_token();
    let environment_token = token.clone();
    let tokens = BotTokenStore::new(
        folder.path().join("discord-bot.legacy.token"),
        None,
        Arc::new(move |_| with_token.then(|| environment_token.clone())),
    );
    let actions = FakeActions::with(vec![BotServerStatus::new(
        0,
        "Exiled Lands",
        BotServerState::Online,
        3,
        40,
        None,
        BotPendingAction::None,
        None,
        None,
    )]);
    actions.instance_count.store(1, Ordering::SeqCst);
    let connector = Arc::new(FakeConnector::default());
    let bot = DiscordBot::new(DiscordBotParts {
        config: config.clone(),
        tokens,
        token_locks: Arc::new(ProcessTokenLocks),
        audit: Arc::new(BotAuditLog::new(folder.path().join("logs"), 200)),
        actions: actions as Arc<dyn BotActions>,
        mod_updates: None,
        connector: connector.clone(),
        webhooks: None,
        webhook_client: None,
        avatar_source: None,
        clock: None,
    });
    Rig { bot: Arc::new(bot), connector, config, token, _folder: folder }
}

impl Rig {
    async fn wait_for_session(&self) -> Arc<FakeSession> {
        for _ in 0..500 {
            if let Some(session) = self.connector.session.lock().unwrap().clone()
                && session.events.lock().unwrap().is_some()
            {
                return session;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the gateway was not started");
    }

    async fn connect(&self, guilds: Vec<u64>) -> Arc<FakeSession> {
        let bot = self.bot.clone();
        let start = tokio::spawn(async move { bot.start(&CancellationToken::new()).await });
        let session = self.wait_for_session().await;
        session.send(GatewayEvent::Ready { guild_ids: guilds });
        start.await.unwrap();
        session
    }

    async fn until(&self, condition: impl Fn(&Rig) -> bool) -> bool {
        for _ in 0..500 {
            if condition(self) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        false
    }

    fn state(&self) -> (DiscordBotState, DiscordBotProblem) {
        let status = self.bot.status();
        (status.state, status.problem)
    }
}

#[tokio::test]
async fn fail_closed_before_discord() {
    let invalid = rig(|c| c.allowed_role_ids.clear(), true);
    invalid.bot.start(&CancellationToken::new()).await;
    assert_eq!(invalid.state(), (DiscordBotState::Error, DiscordBotProblem::InvalidSettings));
    assert!(invalid.connector.logins.load(Ordering::SeqCst) == 0 && !invalid.bot.status().issues.is_empty());

    let no_token = rig(|_| {}, false);
    no_token.bot.start(&CancellationToken::new()).await;
    assert_eq!(no_token.state(), (DiscordBotState::Error, DiscordBotProblem::NoToken));

    let busy = rig(|_| {}, true);
    let held = ProcessTokenLocks.try_acquire(&token_lock_name(&busy.token));
    busy.bot.start(&CancellationToken::new()).await;
    assert_eq!(busy.state(), (DiscordBotState::Error, DiscordBotProblem::TokenInUse));
    assert_eq!(busy.connector.logins.load(Ordering::SeqCst), 0);
    drop(held);

    let rejected = rig(|_| {}, true);
    *rejected.connector.failure.lock().unwrap() = Some(LoginFailure::Rejected("401".into()));
    rejected.bot.start(&CancellationToken::new()).await;
    assert_eq!(rejected.state(), (DiscordBotState::Error, DiscordBotProblem::LoginFailed));
    assert!(ProcessTokenLocks.try_acquire(&token_lock_name(&rejected.token)).is_some(), "The token is free again");
    *rejected.connector.failure.lock().unwrap() = Some(LoginFailure::Unreachable("dns".into()));
    rejected.bot.start(&CancellationToken::new()).await;
    assert_eq!(rejected.state(), (DiscordBotState::Error, DiscordBotProblem::ConnectionLost));
    for r in [invalid, no_token, busy, rejected] {
        r.bot.dispose().await;
    }
}

#[tokio::test]
async fn connected_to_its_server_only() {
    let r = rig(|_| {}, true);
    let mut watch = r.bot.watch_status();
    let session = r.connect(vec![GUILD, OTHER_GUILD]).await;
    assert_eq!(r.state(), (DiscordBotState::Connected, DiscordBotProblem::None));
    let status = r.bot.status();
    assert!(status.guild_name.as_deref() == Some("Exiles Server") && status.bot_name.as_deref() == Some("Trebuchet"));
    assert!(status.latency_ms == 42 && status.connected_since.is_some());
    assert!(watch.has_changed().unwrap_or(false) && watch.borrow_and_update().state == DiscordBotState::Connected);
    assert_eq!(*session.left.lock().unwrap(), [OTHER_GUILD], "Every other server is left");
    let registered = session.registered.lock().unwrap().clone();
    assert!(registered.len() == 1 && registered[0].iter().any(|c| c.name == "restart"));
    assert!(r.until(|_| !session.sent.lock().unwrap().is_empty()).await, "The status message is posted");
    let (channel, message) = session.sent.lock().unwrap()[0].clone();
    assert!(channel == CHANNEL && message.embeds.len() == 1 && message.embeds[0].title.contains("Exiled Lands"));
    assert!(r.until(|r| r.config.lock().unwrap().status_message_ids.contains_key(&0)).await, "and remembered");

    session.send(GatewayEvent::JoinedGuild { id: OTHER_GUILD + 1, name: "Foreign".into() });
    assert!(
        r.until(|_| session.left.lock().unwrap().contains(&(OTHER_GUILD + 1))).await,
        "A server it is invited to is left"
    );

    // An interaction: the roles as delivered, the answer as a new private message.
    let transport = Arc::new(FakeInteractionTransport::default());
    let user = BotRawUser {
        id: OPERATOR,
        display_name: "Op".into(),
        is_bot: false,
        is_webhook: false,
        role_ids: Some(vec![ROLE]),
    };
    let captured = capture_slash(77, &user, Some(GUILD), Some(CHANNEL), "status", &[]);
    session.send(GatewayEvent::Interaction(Box::new(IncomingInteraction { captured, transport: transport.clone() })));
    assert!(r.until(|_| !transport.kinds().is_empty()).await);
    assert_eq!(transport.kinds(), ["respond-new"]);
    let answer = transport.calls.lock().unwrap()[0].1.clone().unwrap();
    assert_eq!(answer.embeds.len(), 1);

    // Without a member object the roles are fetched fresh.
    let fetched = Arc::new(FakeInteractionTransport::default());
    let nobody = BotRawUser { id: SUPER_ADMIN, role_ids: None, ..user.clone() };
    let options = [BotRawOption { name: "instance".into(), value: BotRawValue::Integer(0), options: vec![] }];
    let captured = capture_slash(78, &nobody, Some(GUILD), Some(CHANNEL), "status", &options);
    assert_eq!(captured.interaction.kind, BotInteractionKind::Slash);
    session.send(GatewayEvent::Interaction(Box::new(IncomingInteraction { captured, transport: fetched.clone() })));
    assert!(r.until(|_| !fetched.kinds().is_empty()).await);
    assert_eq!(session.roles_fetched.load(Ordering::SeqCst), 1);
    assert!(
        fetched.calls.lock().unwrap()[0].1.as_ref().unwrap().embeds.len() == 1,
        "The fetched roles let the user in"
    );

    // A stranger gets the neutral answer.
    let stranger = Arc::new(FakeInteractionTransport::default());
    let captured = capture_slash(79, &BotRawUser { id: STRANGER, ..user }, Some(GUILD), Some(CHANNEL), "status", &[]);
    session.send(GatewayEvent::Interaction(Box::new(IncomingInteraction { captured, transport: stranger.clone() })));
    assert!(r.until(|_| !stranger.kinds().is_empty()).await);
    assert_eq!(stranger.calls.lock().unwrap()[0].1.as_ref().unwrap().text, crate::authorizer::PUBLIC_DENY_MESSAGE);

    // The connection drops and comes back.
    session.send(GatewayEvent::Disconnected("reset".into()));
    assert!(r.until(|r| r.state() == (DiscordBotState::Error, DiscordBotProblem::ConnectionLost)).await);
    session.send(GatewayEvent::Connected);
    assert!(r.until(|r| r.state() == (DiscordBotState::Connected, DiscordBotProblem::None)).await);

    // Settings apply without a reconnect: invalid ones keep the bot connected but allow nothing.
    r.config.lock().unwrap().allowed_role_ids.clear();
    r.bot.apply_settings().await;
    assert!(r.state() == (DiscordBotState::Connected, DiscordBotProblem::InvalidSettings) && r.bot.policy().is_none());
    r.config.lock().unwrap().add_role(ROLE);
    r.bot.apply_settings().await;
    assert_eq!(r.state(), (DiscordBotState::Connected, DiscordBotProblem::None));
    assert_eq!(r.connector.logins.load(Ordering::SeqCst), 1);

    let checks = r.bot.check_security().await;
    let item = |kind| checks.iter().find(|x| x.kind == kind).cloned().unwrap();
    assert!(item(BotCheckKind::Token).status == BotCheckStatus::Ok && item(BotCheckKind::Guild).detail == "Exiles");
    assert_eq!(item(BotCheckKind::Connection).detail, "42 ms");

    r.bot.stop().await;
    assert!(r.state() == (DiscordBotState::Stopped, DiscordBotProblem::None) && session.stopped.load(Ordering::SeqCst));
    assert!(ProcessTokenLocks.try_acquire(&token_lock_name(&r.token)).is_some(), "The token is free again");
    r.bot.dispose().await;
    r.bot.dispose().await;
}

#[tokio::test]
async fn a_missing_server_and_failed_commands() {
    let r = rig(|_| {}, true);
    let session = r.connect(vec![OTHER_GUILD]).await;
    assert_eq!(r.state(), (DiscordBotState::Error, DiscordBotProblem::GuildNotFound));
    assert!(
        session.left.lock().unwrap().is_empty(),
        "A typo in the server ID does not throw the bot off the real server"
    );
    assert!(r.until(|_| session.stopped.load(Ordering::SeqCst)).await);

    let r = rig(|_| {}, true);
    let bot = r.bot.clone();
    let start = tokio::spawn(async move { bot.start(&CancellationToken::new()).await });
    let session = r.wait_for_session().await;
    session.register_fails.store(true, Ordering::SeqCst);
    session.send(GatewayEvent::Ready { guild_ids: vec![GUILD] });
    start.await.unwrap();
    assert_eq!(r.state(), (DiscordBotState::Connected, DiscordBotProblem::CommandsNotRegistered));
    session.send(GatewayEvent::LeftGuild { id: GUILD });
    assert!(
        r.until(|r| r.state() == (DiscordBotState::Error, DiscordBotProblem::GuildNotFound)).await,
        "Removed from its server"
    );
    r.bot.dispose().await;
}

#[tokio::test]
async fn status_ids_share_one_write_and_dispose_saves_the_last_round() {
    let r = rig(|_| {}, false);
    let settings = r.bot_settings();
    let path = r.config.lock().unwrap().file_path().to_owned();
    let status = |id| {
        BotServerStatus::new(id, "Server", BotServerState::Online, 0, 40, None, BotPendingAction::None, None, None)
    };
    let channel = Arc::new(crate::fakes::FakeChannel::default());
    let board = crate::board::BotStatusBoard::new(
        FakeActions::with(vec![status(0), status(1)]),
        channel.clone(),
        settings.clone(),
        Arc::new(chrono::Utc::now),
        Default::default(),
        None,
    );
    board.refresh(&CancellationToken::new(), false).await;
    board.refresh(&CancellationToken::new(), false).await;
    let posts = channel.posts();
    assert_eq!(posts.len(), 2);
    assert!(!path.with_extension("json.bak").exists(), "no intermediate or redundant write");
    let first = DiscordBotConfig::load_strict(&path).unwrap();
    assert_eq!(first.status_message_ids, [(0, posts[0].1), (1, posts[1].1)].into());
    settings.set_status_message_id(0, 0);
    settings.set_status_message_id(2, 300);
    assert_eq!(DiscordBotConfig::load_strict(&path).unwrap(), first);
    r.bot.dispose().await;
    let last = DiscordBotConfig::load_strict(&path).unwrap();
    assert_eq!(last.status_message_ids, [(1, posts[1].1), (2, 300)].into());
}

#[tokio::test]
async fn dispose_retries_a_failed_status_write() {
    let r = rig(|_| {}, false);
    let path = r.config.lock().unwrap().file_path().to_owned();
    let blocker = path.with_extension("json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    let settings = r.bot_settings();
    settings.set_status_message_id(0, 123);
    settings.flush_status_messages().await;
    assert!(!path.exists());
    assert_eq!(settings.status_message_id(0), 123);
    std::fs::remove_dir(blocker).unwrap();
    r.bot.dispose().await;
    assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().status_message_ids[&0], 123);
}

#[tokio::test]
async fn posts_during_a_panel_save_keep_the_latest_settings_and_ids() {
    let r = rig(|_| {}, false);
    let settings = r.bot_settings();
    crate::service::edit_bot_config(&r.config, |snapshot| {
        assert!(r.config.try_lock().is_ok(), "readers can access the settings during a write");
        snapshot.auto_start = true;
        settings.set_board_message(GUILD, CHANNEL, 0, 123);
        snapshot.save().unwrap();
    });
    settings.set_board_message(OTHER_GUILD, CHANNEL, 0, 456);
    settings.set_board_message(GUILD, CHANNEL + 1, 0, 789);
    settings.flush_status_messages().await;
    let saved = DiscordBotConfig::load_strict(r.config.lock().unwrap().file_path()).unwrap();
    assert!(saved.auto_start);
    assert_eq!(saved.status_message_ids, [(0, 123)].into());
    r.bot.dispose().await;
}

#[tokio::test]
async fn the_admin_channel_moves() {
    let r = rig(|_| {}, true);
    let _session = r.connect(vec![GUILD]).await;
    let other = 400_000_000_000_000_007;
    r.config.lock().unwrap().status_message_ids.insert(0, 123_456_789_012_345_678);
    let settings: &dyn crate::interaction::BotSettings = &*r.bot_settings();
    settings.set_admin_channel(other).await.unwrap();
    assert!(r.bot.admin_channel_id() == other && r.config.lock().unwrap().status_message_ids.is_empty());
    let saved = DiscordBotConfig::load_strict(r.config.lock().unwrap().file_path()).unwrap();
    assert_eq!(saved.allowed_channel_ids, [other], "The admin channel is saved");
    r.bot.dispose().await;
}

impl Rig {
    fn bot_settings(&self) -> Arc<dyn crate::interaction::BotSettings> {
        self.bot.settings_for_tests()
    }
}
