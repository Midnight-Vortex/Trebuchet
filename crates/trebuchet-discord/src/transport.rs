//! The Discord connection behind traits, so the service is tested without Discord: a connector logs in over REST and gives
//! a session; the session runs the gateway (Guilds intent only) and reports what happens as [`GatewayEvent`]s, answers
//! interactions through an [`InteractionTransport`], writes into channels as a [`ChannelTransport`] and changes the bot
//! account as a [`BotAccountClient`]. The real implementation is [`crate::twilight_transport`]; the parts of
//! `DiscordBotService.cs` that touched Discord.Net map onto these methods.

use crate::channel::ChannelTransport;
use crate::command_registry::CommandDefinition;
use crate::identity::BotAccountClient;
use crate::interaction::{BotCapturedInteraction, BotError};
use crate::responder::InteractionTransport;
use crate::security::BotGuildSnapshot;
use async_trait::async_trait;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Why the login failed (the classification of `ClassifyLoginFailure`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoginFailure {
    /// Discord refused the token (401/403, or a token of the wrong form).
    #[error("Discord refused the token: {0}")]
    Rejected(String),
    /// Discord could not be reached.
    #[error("Discord could not be reached: {0}")]
    Unreachable(String),
    /// Something else.
    #[error("{0}")]
    Other(String),
}

/// The level of a line of the Discord library (`LogSeverity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryLogLevel {
    /// Error.
    Error,
    /// Warning.
    Warning,
    /// Information.
    Info,
    /// Debug.
    Debug,
}

/// A command, click or window that arrived, captured on the gateway task, with its way to answer.
pub struct IncomingInteraction {
    /// What was asked, the roles as this interaction delivered them.
    pub captured: BotCapturedInteraction,
    /// How it is answered.
    pub transport: Arc<dyn InteractionTransport>,
}

/// What the gateway reports (the Discord.Net events the service subscribed to).
pub enum GatewayEvent {
    /// Ready, with every server of the bot available (`Ready` after the guilds were downloaded).
    Ready {
        /// The servers the bot is on.
        guild_ids: Vec<u64>,
    },
    /// The gateway is connected (again): a new session or a resume (`Connected`).
    Connected,
    /// The gateway lost its connection (`Disconnected`); the text is safe for a log.
    Disconnected(String),
    /// The heartbeat latency changed (`LatencyUpdated`).
    Latency(i32),
    /// The bot was added to a server (`JoinedGuild`).
    JoinedGuild {
        /// The server.
        id: u64,
        /// Its name.
        name: String,
    },
    /// The bot left a server or was removed from it (`LeftGuild`).
    LeftGuild {
        /// The server.
        id: u64,
    },
    /// An interaction (`SlashCommandExecuted`, `ButtonExecuted`, `SelectMenuExecuted`, `ModalSubmitted`).
    Interaction(Box<IncomingInteraction>),
    /// A line of the library for the log (`Log`); redacted again before it is written.
    Log(LibraryLogLevel, String),
}

/// Logs in (port of the REST login of `StartCoreAsync`).
#[async_trait]
pub trait DiscordConnector: Send + Sync {
    /// A session for the token, or why not. Nothing is connected to the gateway yet.
    async fn login(&self, token: &str) -> Result<Arc<dyn DiscordSession>, LoginFailure>;
}

/// One logged in connection (the `DiscordSocketClient` of a session). Dropping it after [`stop`](Self::stop) ends it.
#[async_trait]
pub trait DiscordSession: ChannelTransport + BotAccountClient + Send + Sync {
    /// Connects the gateway; its events arrive on the receiver until [`stop`](Self::stop). The gateway reconnects by
    /// itself.
    async fn start(&self) -> Result<mpsc::UnboundedReceiver<GatewayEvent>, BotError>;
    /// Disconnects and logs out.
    async fn stop(&self);
    /// The name of a server the bot is on.
    fn guild_name(&self, guild_id: u64) -> Option<String>;
    /// The name of the bot account.
    fn bot_name(&self) -> Option<String>;
    /// The gateway latency in ms, -1 when unknown.
    fn latency_ms(&self) -> i32;
    /// Leaves a server.
    async fn leave_guild(&self, guild_id: u64) -> Result<(), BotError>;
    /// Replaces the commands of the server with these (context flags first, without them on HTTP 400) and removes every
    /// global command of the application (`DiscordNetCommandRegistrar.RegisterAsync`).
    async fn register_commands(&self, guild_id: u64, commands: &[CommandDefinition]) -> Result<(), BotError>;
    /// The roles of a member, fetched fresh over REST (`GetGuildUserAsync`).
    async fn member_roles(&self, guild_id: u64, user_id: u64) -> Result<Vec<u64>, BotError>;
    /// The server as the bot sees it (`BotSecurityChecks.SnapshotOf`), `None` when it is not known.
    fn snapshot(&self, guild_id: u64, admin_channel_id: u64) -> Option<BotGuildSnapshot>;
}
