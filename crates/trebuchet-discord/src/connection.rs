//! The states of the bot as the panel and the host see them (port of the enums of `IDiscordBotService.cs`) and the
//! rules of their changes (port of `BotConnectionStateMachine.cs`). Pure, so every transition is tested.

use crate::command::bot_id;
use std::fmt;

/// The state of the bot (port of `DiscordBotState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiscordBotState {
    /// Not running.
    #[default]
    Stopped,
    /// Connecting.
    Starting,
    /// Connected to its server.
    Connected,
    /// Disconnecting.
    Stopping,
    /// Something is wrong, see the problem.
    Error,
}

impl fmt::Display for DiscordBotState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What is wrong (port of `DiscordBotProblem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiscordBotProblem {
    /// Nothing.
    #[default]
    None,
    /// No token.
    NoToken,
    /// The settings are not valid.
    InvalidSettings,
    /// Another Trebuchet already runs a bot with this token.
    TokenInUse,
    /// Discord refused the token.
    LoginFailed,
    /// The configured server is not there.
    GuildNotFound,
    /// No connection to Discord.
    ConnectionLost,
    /// Something else.
    Unknown,
    /// Connected, but the slash commands could not be registered.
    CommandsNotRegistered,
}

impl fmt::Display for DiscordBotProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// The items of the "check security" list (port of `BotCheckKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotCheckKind {
    /// The token.
    Token,
    /// The settings.
    Settings,
    /// The server.
    Guild,
    /// The allowed roles exist.
    Roles,
    /// No @everyone role.
    EveryoneRole,
    /// The bot is on no other server.
    OtherGuilds,
    /// The bot has no administrator permission.
    AdministratorPermission,
    /// The admin channel.
    Channel,
    /// The connection.
    Connection,
}

/// Traffic light of an item (port of `BotCheckStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotCheckStatus {
    /// Green.
    Ok,
    /// Yellow.
    Warning,
    /// Red.
    Error,
}

/// One item of the security check (port of `BotCheckItem`). The detail is short and never holds the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCheckItem {
    /// What was checked.
    pub kind: BotCheckKind,
    /// The result.
    pub status: BotCheckStatus,
    /// More about it.
    pub detail: String,
}

impl BotCheckItem {
    /// An item.
    pub fn new(kind: BotCheckKind, status: BotCheckStatus, detail: impl Into<String>) -> Self {
        Self { kind, status, detail: detail.into() }
    }
}

/// What happened to the connection (port of `BotConnectionEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotConnectionEvent {
    /// The start began.
    Starting,
    /// The settings are not valid.
    SettingsInvalid,
    /// No token.
    TokenMissing,
    /// The token is in use.
    TokenBusy,
    /// Discord refused the token.
    LoginRejected,
    /// Discord could not be reached for the login.
    LoginUnreachable,
    /// The gateway is connected (again): new session or resumed.
    GatewayConnected,
    /// The gateway lost its connection.
    GatewayDisconnected,
    /// Ready, and the configured server is there.
    ReadyVerified,
    /// Ready and the server is there, but the slash commands could not be registered.
    ReadyVerifiedCommandsFailed,
    /// The configured server is not there, or the bot was removed from it.
    GuildMissing,
    /// No ready within the connect deadline (the gateway keeps trying).
    ConnectDeadline,
    /// The settings were applied.
    SettingsApplied,
    /// Stopping.
    Stopping,
    /// Stopped.
    Stopped,
    /// Failed for another reason.
    Failed,
}

/// The next state and problem (`BotConnectionStateMachine.Next`). `guild_verified`: this connection had a ready with the
/// configured server. `settings_valid`: the settings give a policy (invalid ones keep the bot connected but allow
/// nothing).
pub fn next_state(
    state: DiscordBotState,
    problem: DiscordBotProblem,
    event: BotConnectionEvent,
    guild_verified: bool,
    settings_valid: bool,
) -> (DiscordBotState, DiscordBotProblem) {
    use BotConnectionEvent as E;
    use DiscordBotProblem as P;
    use DiscordBotState as S;
    let healthy = if settings_valid { P::None } else { P::InvalidSettings };
    // News that say nothing about the commands keep a pending "commands not registered".
    let keep = if settings_valid && problem == P::CommandsNotRegistered { problem } else { healthy };
    // Gateway news only count while the bot is meant to run and connecting or connected.
    let live = matches!(state, S::Starting | S::Connected) || (state == S::Error && problem == P::ConnectionLost);
    match event {
        E::Starting => (S::Starting, P::None),
        E::SettingsInvalid => (S::Error, P::InvalidSettings),
        E::TokenMissing => (S::Error, P::NoToken),
        E::TokenBusy => (S::Error, P::TokenInUse),
        E::LoginRejected => (S::Error, P::LoginFailed),
        E::LoginUnreachable => (S::Error, P::ConnectionLost),
        E::GuildMissing => (S::Error, P::GuildNotFound),
        E::Failed => (S::Error, P::Unknown),
        E::Stopping => (S::Stopping, P::None),
        E::Stopped => (S::Stopped, P::None),
        E::ReadyVerified if live => (S::Connected, healthy),
        E::ReadyVerifiedCommandsFailed if live => {
            (S::Connected, if settings_valid { P::CommandsNotRegistered } else { healthy })
        }
        // Back after a resume: only connected when this connection had seen the server.
        E::GatewayConnected if live && guild_verified => (S::Connected, keep),
        // While starting a lost connection is retried, the deadline decides.
        E::GatewayDisconnected if state == S::Connected => (S::Error, P::ConnectionLost),
        E::ConnectDeadline if state == S::Starting => (S::Error, P::ConnectionLost),
        E::SettingsApplied if state == S::Connected => (S::Connected, keep),
        _ => (state, problem),
    }
}

/// Which servers the bot leaves (`PlanGuilds`): only when the configured server is there. If it is missing the settings
/// are likely wrong, the bot disconnects and leaves nothing, so a typo in the server ID does not throw it off the real one.
pub fn plan_guilds(configured_guild: u64, guilds: &[u64]) -> (bool, Vec<u64>) {
    let mut all: Vec<u64> = Vec::new();
    for guild in guilds {
        if !all.contains(guild) {
            all.push(*guild);
        }
    }
    let found = bot_id::is_valid(configured_guild) && all.contains(&configured_guild);
    let leave = if found { all.into_iter().filter(|g| *g != configured_guild).collect() } else { Vec::new() };
    (found, leave)
}

#[cfg(test)]
mod tests {
    use super::*;
    use BotConnectionEvent as E;
    use DiscordBotProblem as P;
    use DiscordBotState as S;

    #[test]
    fn transitions() {
        assert_eq!(next_state(S::Stopped, P::None, E::Starting, false, true), (S::Starting, P::None));
        assert_eq!(next_state(S::Starting, P::None, E::ReadyVerified, true, true), (S::Connected, P::None));
        assert_eq!(next_state(S::Starting, P::None, E::ReadyVerified, true, false), (S::Connected, P::InvalidSettings));
        assert_eq!(
            next_state(S::Starting, P::None, E::ReadyVerifiedCommandsFailed, true, true),
            (S::Connected, P::CommandsNotRegistered)
        );
        assert_eq!(
            next_state(S::Connected, P::None, E::GatewayDisconnected, true, true),
            (S::Error, P::ConnectionLost)
        );
        assert_eq!(next_state(S::Error, P::ConnectionLost, E::GatewayConnected, true, true), (S::Connected, P::None));
        assert_eq!(
            next_state(S::Error, P::ConnectionLost, E::GatewayConnected, false, true),
            (S::Error, P::ConnectionLost)
        );
        assert_eq!(next_state(S::Starting, P::None, E::GatewayDisconnected, false, true), (S::Starting, P::None));
        assert_eq!(next_state(S::Starting, P::None, E::ConnectDeadline, false, true), (S::Error, P::ConnectionLost));
        assert_eq!(next_state(S::Connected, P::None, E::ConnectDeadline, true, true), (S::Connected, P::None));
        assert_eq!(
            next_state(S::Connected, P::CommandsNotRegistered, E::SettingsApplied, true, true),
            (S::Connected, P::CommandsNotRegistered)
        );
        assert_eq!(
            next_state(S::Connected, P::CommandsNotRegistered, E::SettingsApplied, true, false),
            (S::Connected, P::InvalidSettings)
        );
        assert_eq!(next_state(S::Stopped, P::None, E::SettingsApplied, false, true), (S::Stopped, P::None));
        assert_eq!(
            next_state(S::Stopped, P::None, E::ReadyVerified, true, true),
            (S::Stopped, P::None),
            "late news of an old connection"
        );
        assert_eq!(next_state(S::Error, P::LoginFailed, E::GatewayConnected, true, true), (S::Error, P::LoginFailed));
        for (event, problem) in [
            (E::SettingsInvalid, P::InvalidSettings),
            (E::TokenMissing, P::NoToken),
            (E::TokenBusy, P::TokenInUse),
            (E::LoginRejected, P::LoginFailed),
            (E::LoginUnreachable, P::ConnectionLost),
            (E::GuildMissing, P::GuildNotFound),
            (E::Failed, P::Unknown),
        ] {
            assert_eq!(next_state(S::Starting, P::None, event, false, true), (S::Error, problem));
        }
        assert_eq!(next_state(S::Connected, P::None, E::Stopping, true, true), (S::Stopping, P::None));
        assert_eq!(next_state(S::Stopping, P::None, E::Stopped, true, true), (S::Stopped, P::None));
    }

    #[test]
    fn guilds_are_left_only_when_the_configured_one_is_there() {
        let guild = 100_000_000_000_000_001;
        let other = 100_000_000_000_000_002;
        assert_eq!(plan_guilds(guild, &[guild, other, other]), (true, vec![other]));
        assert_eq!(plan_guilds(guild, &[other]), (false, vec![]));
        assert_eq!(plan_guilds(5, &[5, other]), (false, vec![]));
        assert_eq!(plan_guilds(guild, &[]), (false, vec![]));
    }
}
