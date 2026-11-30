//! The Discord bot of Trebuchet (port of `TrebuchetLib/DiscordBot`).
//!
//! The bot runs inside Trebuchet (the window or `boulder bot`) with one outgoing gateway connection to Discord. Authorized
//! people postpone, cancel or (when allowed) restart, stop and start servers with slash commands and the buttons of a
//! status message. Security comes first: a user needs the ID on the list **and** one of the roles, on the one configured
//! server, in the admin channel; everything is checked again for every click, every refusal is neutral, inputs are
//! cleaned, actions are bounded and logged, and the token never reaches a file, a log or a message.
//!
//! The crate does not know the launcher or the operating system. It defines what it needs:
//!
//! - [`actions::BotActions`] and [`actions::BotModUpdates`]: the launcher behind the bot (port of `IBotActions`,
//!   `IBotModUpdates`); [`launcher_bridge`] holds the pure mapping of the launcher's server status for the adapter.
//! - [`secrets::SecretStore`] and [`secrets::BotTokenLocks`]: DPAPI and the machine wide mutex of the OS layer.
//! - [`transport`]: the Discord connection behind traits (gateway session, interaction transport, channel transport),
//!   with the real implementation in `twilight_transport` (feature `twilight`, on by default).
//! - [`host`]: the headless loop of `boulder bot` as a library function, with [`host::BotHostParts`] for the launcher.
//!
//! Everything else (permission checks, rate limits, questions, status message, audit log, community and mod update logs,
//! bot identity, security checks, texts) is plain Rust and tested against fakes.

pub mod actions;
pub mod audit;
pub mod audit_feed;
pub mod audit_texts;
pub mod authorizer;
pub mod board;
pub mod channel;
pub mod command;
pub mod command_registry;
pub mod community_log;
pub mod config;
pub mod connection;
pub mod discord_log;
pub mod gate;
pub mod handler;
pub mod host;
pub mod identity;
pub mod input_rules;
pub mod interaction;
pub mod launcher_bridge;
pub mod mod_updates;
pub mod os_secrets;
pub mod policy;
pub mod questions;
pub mod render;
pub mod responder;
pub mod secrets;
pub mod security;
pub mod send_queue;
pub mod service;
pub mod status_message;
pub mod texts;
pub mod token;
pub mod transport;
#[cfg(feature = "twilight")]
pub mod twilight_transport;
pub mod util;
pub mod webhook;

#[cfg(test)]
mod board_tests;
#[cfg(test)]
mod community_tests;
#[cfg(test)]
pub(crate) mod fakes;
#[cfg(test)]
mod handler_tests;
#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod service_tests;

pub use actions::{
    BotActionOutcome, BotActionResult, BotActions, BotModUpdates, BotModVersion, BotUpdateInfo, WorkshopChange,
};
pub use command::{BotCommand, BotLevel};
pub use config::DiscordBotConfig;
pub use connection::{BotCheckItem, BotCheckKind, BotCheckStatus, DiscordBotProblem, DiscordBotState};
pub use host::{BotHost, BotHostExitCode, BotHostLog, BotHostParts, BotHostTimings};
pub use launcher_bridge::{LauncherProcessState, LauncherServerStatus};
pub use os_secrets::{DpapiSecretStore, OsTokenLocks};
pub use policy::{BotConfigIssue, BotConfigIssueKind, BotPolicy};
pub use secrets::{BotLockGuard, BotTokenLocks, BotTokenStore, BotWebhookStore, SecretStore};
pub use service::{DiscordBot, DiscordBotParts, DiscordBotService, DiscordBotStatus};
pub use status_message::{BotPendingAction, BotServerState, BotServerStatus};
pub use transport::{DiscordConnector, DiscordSession};
#[cfg(feature = "twilight")]
pub use twilight_transport::TwilightConnector;
