//! The double check (port of `BotAuthorizer.cs`): a request is allowed only when it comes from the right server, the
//! right channel and a user whose ID is on the list **and** who has one of the allowed roles. Every check has to pass, in
//! this order, and any doubt means "no".

use crate::command::{BotCommand, BotLevel, bot_id, level_of};
use crate::policy::BotPolicy;
use std::fmt;

/// What the bot knows about a command or click, taken from the message Discord delivered (port of `BotRequest`): IDs
/// only, the roles as sent in this very interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRequest {
    /// The user.
    pub user_id: u64,
    /// The server, `None` in a direct message.
    pub guild_id: Option<u64>,
    /// The channel.
    pub channel_id: Option<u64>,
    /// The roles of the member, `None` when unknown.
    pub role_ids: Option<Vec<u64>>,
    /// Not a bot and not a webhook.
    pub is_human: bool,
    /// What is asked for.
    pub command: BotCommand,
    /// The interaction (0: none).
    pub interaction_id: u64,
}

/// Why a request was refused (port of `BotDenyReason`). The user only gets the neutral message, the reason is for the
/// local log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotDenyReason {
    /// Not refused.
    None,
    /// No valid settings.
    NoPolicy,
    /// A direct message.
    NotInGuild,
    /// Another server.
    WrongGuild,
    /// A bot or webhook.
    NotHuman,
    /// Not the admin channel.
    WrongChannel,
    /// The user is not on the list.
    NotListedUser,
    /// The user has none of the roles.
    MissingRole,
    /// The command is switched off.
    CommandDisabled,
    /// Only for the super admin.
    LevelTooLow,
    /// Something went wrong in the check.
    Error,
}

impl fmt::Display for BotDenyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// The decision (port of `BotDecision`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotDecision {
    /// Allowed.
    pub allowed: bool,
    /// Why not.
    pub reason: BotDenyReason,
}

impl BotDecision {
    /// Allowed.
    pub const ALLOW: BotDecision = BotDecision { allowed: true, reason: BotDenyReason::None };

    /// Refused for a reason.
    pub fn deny(reason: BotDenyReason) -> Self {
        Self { allowed: false, reason }
    }
}

/// The same text for every reason: it does not tell whether the ID or the role was missing (`BotDecision.PublicMessage`).
pub const PUBLIC_DENY_MESSAGE: &str = "Keine Berechtigung.";

/// The double check (`BotAuthorizer.Authorize`). The command switches limit the other users; the super admin may use
/// every command, but still needs the server, the channel, the ID and the role.
pub fn authorize(policy: Option<&BotPolicy>, request: Option<&BotRequest>) -> BotDecision {
    let Some(policy) = policy else {
        return BotDecision::deny(BotDenyReason::NoPolicy);
    };
    let Some(request) = request else {
        return BotDecision::deny(BotDenyReason::Error);
    };
    // 1. Only on the server, never in a direct message.
    let Some(guild_id) = request.guild_id else {
        return BotDecision::deny(BotDenyReason::NotInGuild);
    };
    // 2. Only on the one configured server.
    if guild_id != policy.guild_id {
        return BotDecision::deny(BotDenyReason::WrongGuild);
    }
    // 3. Only real users: no bots, no webhooks.
    if !request.is_human {
        return BotDecision::deny(BotDenyReason::NotHuman);
    }
    // 4. Only in the admin channel. The channel command works from the channel to be set.
    if request.command != BotCommand::SetChannel
        && !policy.channel_ids.is_empty()
        && !request.channel_id.is_some_and(|c| policy.channel_ids.contains(&c))
    {
        return BotDecision::deny(BotDenyReason::WrongChannel);
    }
    // 5. The user ID has to be on the list (the super admin always is).
    if !bot_id::is_valid(request.user_id) || !policy.user_ids.contains(&request.user_id) {
        return BotDecision::deny(BotDenyReason::NotListedUser);
    }
    // 6. And the user needs one of the allowed roles. Either alone is not enough.
    if !request.role_ids.as_ref().is_some_and(|roles| roles.iter().any(|r| policy.role_ids.contains(r))) {
        return BotDecision::deny(BotDenyReason::MissingRole);
    }
    // 7. The command has to be switched on for the other users. The super admin always has every right.
    let is_super_admin = request.user_id == policy.super_admin_user_id;
    if !is_super_admin && !policy.is_command_enabled(request.command) {
        return BotDecision::deny(BotDenyReason::CommandDisabled);
    }
    // 8. Super admin commands only for the super admin.
    if level_of(request.command) == BotLevel::SuperAdmin && !is_super_admin {
        return BotDecision::deny(BotDenyReason::LevelTooLow);
    }
    BotDecision::ALLOW
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::BotPolicy;
    use crate::policy::tests::*;

    fn request(
        user: u64,
        guild: Option<u64>,
        channel: Option<u64>,
        roles: &[u64],
        human: bool,
        command: BotCommand,
    ) -> BotRequest {
        BotRequest {
            user_id: user,
            guild_id: guild,
            channel_id: channel,
            role_ids: Some(roles.to_vec()),
            is_human: human,
            command,
            interaction_id: 0,
        }
    }

    fn ok(user: u64) -> BotRequest {
        request(user, Some(GUILD), Some(CHANNEL), &[ROLE], true, BotCommand::Status)
    }

    fn reason(policy: &BotPolicy, request: BotRequest) -> BotDenyReason {
        authorize(Some(policy), Some(&request)).reason
    }

    #[test]
    fn the_double_check() {
        let policy = policy_of(&valid_config());
        assert!(authorize(Some(&policy), Some(&ok(OPERATOR))).allowed);
        assert!(authorize(Some(&policy), Some(&ok(SUPER_ADMIN))).allowed);
        assert_eq!(
            reason(&policy, BotRequest { role_ids: Some(vec![OTHER_ROLE]), ..ok(SUPER_ADMIN) }),
            BotDenyReason::MissingRole
        );
        assert_eq!(reason(&policy, BotRequest { role_ids: Some(vec![]), ..ok(OPERATOR) }), BotDenyReason::MissingRole);
        assert_eq!(
            reason(&policy, BotRequest { role_ids: Some(vec![OTHER_ROLE, GUILD]), ..ok(OPERATOR) }),
            BotDenyReason::MissingRole
        );
        assert_eq!(reason(&policy, ok(STRANGER)), BotDenyReason::NotListedUser);
        assert_eq!(
            reason(&policy, BotRequest { role_ids: Some(vec![]), ..ok(STRANGER) }),
            BotDenyReason::NotListedUser
        );
        assert_eq!(reason(&policy, BotRequest { guild_id: None, ..ok(OPERATOR) }), BotDenyReason::NotInGuild);
        assert_eq!(
            reason(&policy, BotRequest { guild_id: Some(GUILD + 1), ..ok(OPERATOR) }),
            BotDenyReason::WrongGuild
        );
        assert_eq!(reason(&policy, BotRequest { is_human: false, ..ok(OPERATOR) }), BotDenyReason::NotHuman);
        assert_eq!(reason(&policy, ok(0)), BotDenyReason::NotListedUser);
        assert_eq!(authorize(None, Some(&ok(OPERATOR))).reason, BotDenyReason::NoPolicy);
        assert_eq!(authorize(Some(&policy), None).reason, BotDenyReason::Error);
        assert_eq!(reason(&policy, BotRequest { role_ids: None, ..ok(OPERATOR) }), BotDenyReason::MissingRole);
    }

    #[test]
    fn only_the_full_combination_allows() {
        let mut config = valid_config();
        config.allowed_channel_ids = vec![CHANNEL];
        let policy = policy_of(&config);
        for mask in 0..16 {
            let (guild_ok, user_ok, role_ok, channel_ok) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0);
            let decision = authorize(
                Some(&policy),
                Some(&request(
                    if user_ok { OPERATOR } else { STRANGER },
                    Some(if guild_ok { GUILD } else { GUILD + 5 }),
                    Some(if channel_ok { CHANNEL } else { OTHER_CHANNEL }),
                    &[if role_ok { ROLE } else { OTHER_ROLE }],
                    true,
                    BotCommand::Status,
                )),
            );
            assert_eq!(decision.allowed, guild_ok && user_ok && role_ok && channel_ok, "mask {mask}");
        }
    }

    #[test]
    fn commands_and_levels() {
        let policy = policy_of(&valid_config());
        let with = |user, command| BotRequest { command, ..ok(user) };
        assert_eq!(reason(&policy, with(OPERATOR, BotCommand::Stop)), BotDenyReason::CommandDisabled);
        assert_eq!(reason(&policy, with(OPERATOR, BotCommand::SetChannel)), BotDenyReason::LevelTooLow);
        assert!(authorize(Some(&policy), Some(&with(SUPER_ADMIN, BotCommand::SetChannel))).allowed);
        let mut all_on = valid_config();
        for command in BotCommand::ALL {
            all_on.set_enabled(command, true);
        }
        let all_on = policy_of(&all_on);
        assert!(authorize(Some(&all_on), Some(&with(OPERATOR, BotCommand::Stop))).allowed);
        assert!(authorize(Some(&all_on), Some(&with(OPERATOR, BotCommand::RestartNow))).allowed);
        assert_eq!(reason(&all_on, with(OPERATOR, BotCommand::Start)), BotDenyReason::LevelTooLow);
        assert_eq!(reason(&all_on, with(OPERATOR, BotCommand::Update)), BotDenyReason::LevelTooLow);
        assert!(BotCommand::ALL.iter().all(|c| authorize(Some(&policy), Some(&with(SUPER_ADMIN, *c))).allowed));
        assert!(BotCommand::ALL.iter().filter(|c| !policy.is_command_enabled(**c)).all(|c| reason(
            &policy,
            with(OPERATOR, *c)
        )
            == BotDenyReason::CommandDisabled));
        let stop = with(SUPER_ADMIN, BotCommand::Stop);
        assert_eq!(
            reason(&policy, BotRequest { role_ids: Some(vec![OTHER_ROLE]), ..stop.clone() }),
            BotDenyReason::MissingRole
        );
        assert!(
            authorize(Some(&policy), Some(&BotRequest { channel_id: Some(OTHER_CHANNEL), ..stop.clone() })).allowed
        );
        assert_eq!(
            reason(&policy, BotRequest { guild_id: Some(GUILD + 1), ..stop.clone() }),
            BotDenyReason::WrongGuild
        );
        assert_eq!(reason(&policy, BotRequest { is_human: false, ..stop.clone() }), BotDenyReason::NotHuman);
        let mut bound = valid_config();
        bound.set_admin_channel(CHANNEL).unwrap();
        let bound = policy_of(&bound);
        assert_eq!(reason(&bound, BotRequest { channel_id: Some(OTHER_CHANNEL), ..stop }), BotDenyReason::WrongChannel);
    }

    #[test]
    fn the_admin_channel_restricts_but_can_be_set_from_elsewhere() {
        let mut config = valid_config();
        config.set_admin_channel(CHANNEL).unwrap();
        let policy = policy_of(&config);
        assert_eq!(
            reason(&policy, BotRequest { channel_id: Some(OTHER_CHANNEL), ..ok(OPERATOR) }),
            BotDenyReason::WrongChannel
        );
        assert_eq!(reason(&policy, BotRequest { channel_id: None, ..ok(OPERATOR) }), BotDenyReason::WrongChannel);
        let set = |user| BotRequest { channel_id: Some(OTHER_CHANNEL), command: BotCommand::SetChannel, ..ok(user) };
        assert!(authorize(Some(&policy), Some(&set(SUPER_ADMIN))).allowed);
        assert_eq!(reason(&policy, set(OPERATOR)), BotDenyReason::LevelTooLow);
        assert_eq!(reason(&policy, set(STRANGER)), BotDenyReason::NotListedUser);
    }

    #[test]
    fn a_policy_is_a_copy() {
        let mut live = valid_config();
        let copy = policy_of(&live);
        live.remove_role(ROLE);
        live.allowed_user_ids.clear();
        assert!(authorize(Some(&copy), Some(&ok(OPERATOR))).allowed);
        assert!(!BotPolicy::create(Some(&live)).is_valid());
    }
}
