//! Sample data of the panel (`--demo`, screenshots): a bot that is set up and connected. Nothing is read from or written
//! to disk; Start, Stop and the check only change what is shown.

use super::rows::seconds_ago;
use std::collections::BTreeSet;
use trebuchet_discord::audit::{BotAuditEntry, BotAuditResult};
use trebuchet_discord::security::{BotChannelAccess, BotGuildSnapshot, BotSecurityInput, build_security_checks};
use trebuchet_discord::{BotCheckItem, BotCommand, DiscordBotConfig, DiscordBotState, DiscordBotStatus};

const GUILD: u64 = 100_000_000_000_000_001;
const SUPER_ADMIN: u64 = 200_000_000_000_000_001;
const ROLE: u64 = 300_000_000_000_000_001;
const CHANNEL: u64 = 400_000_000_000_000_001;
const GUILD_NAME: &str = "Schatten & Licht";

/// Settings that are complete and valid.
pub fn config() -> DiscordBotConfig {
    let mut config = DiscordBotConfig {
        auto_start: true,
        guild_id: GUILD,
        super_admin_user_id: SUPER_ADMIN,
        allowed_user_ids: vec![200_000_000_000_000_002, 200_000_000_000_000_003],
        allowed_role_ids: vec![ROLE],
        audit_channel_id: 400_000_000_000_000_002,
        audit_name: "Wächter".into(),
        community_enabled: true,
        community_name: GUILD_NAME.into(),
        mod_updates_enabled: true,
        mod_updates_name: "Mod Watcher".into(),
        ..DiscordBotConfig::default()
    };
    config.set_enabled(BotCommand::RestartNow, true);
    config.allowed_channel_ids = vec![CHANNEL];
    config
}

/// The bot as it runs for some hours.
pub fn connected_status() -> DiscordBotStatus {
    DiscordBotStatus {
        state: DiscordBotState::Connected,
        bot_name: Some("Trebuchet".into()),
        guild_name: Some(GUILD_NAME.into()),
        latency_ms: 42,
        connected_since: Some(seconds_ago(3 * 3600 + 12 * 60)),
        ..DiscordBotStatus::default()
    }
}

pub fn stopped_status() -> DiscordBotStatus {
    DiscordBotStatus { latency_ms: -1, ..DiscordBotStatus::default() }
}

/// A connected bot on a well set up server: everything green.
pub fn checks(config: &DiscordBotConfig) -> Vec<BotCheckItem> {
    build_security_checks(&BotSecurityInput {
        token_stored: true,
        token_readable: true,
        issues: trebuchet_discord::BotPolicy::create(Some(config)).issues,
        guild_id: config.guild_id,
        role_ids: config.allowed_role_ids.clone(),
        admin_channel_id: config.allowed_channel_ids.first().copied().unwrap_or(0),
        connected: true,
        live: Some(BotGuildSnapshot {
            guild_id: config.guild_id,
            guild_name: GUILD_NAME.into(),
            role_ids: config.allowed_role_ids.iter().copied().collect::<BTreeSet<_>>(),
            other_guild_ids: Vec::new(),
            bot_is_administrator: Some(false),
            admin_channel: Some(BotChannelAccess {
                exists: true,
                in_guild: true,
                can_view: true,
                can_send: true,
                can_embed: true,
            }),
            latency_ms: 42,
        }),
    })
}

/// A few entries of the audit log, newest first.
pub fn audit_entries() -> Vec<BotAuditEntry> {
    let entry = |ago: i64, result, user_id, user_name: &str, command, parameters: &str, detail: &str| BotAuditEntry {
        time: seconds_ago(ago),
        result,
        user_id,
        user_name: user_name.into(),
        guild_id: GUILD,
        channel_id: CHANNEL,
        command: Some(command),
        parameters: parameters.into(),
        detail: detail.into(),
    };
    vec![
        entry(
            240,
            BotAuditResult::Executed,
            200_000_000_000_000_002,
            "Vala",
            BotCommand::Postpone,
            "instance=0 minutes=30",
            "under way",
        ),
        entry(
            250,
            BotAuditResult::Allowed,
            200_000_000_000_000_002,
            "Vala",
            BotCommand::Postpone,
            "instance=0 minutes=30",
            "",
        ),
        entry(
            1_810,
            BotAuditResult::Denied,
            200_000_000_000_000_099,
            "Fremder",
            BotCommand::Stop,
            "instance=1",
            "MissingRole",
        ),
        entry(
            3_600,
            BotAuditResult::Executed,
            SUPER_ADMIN,
            "Totchinuko",
            BotCommand::RestartNow,
            "instance=1 delay=5",
            "under way",
        ),
        entry(7_300, BotAuditResult::Executed, 200_000_000_000_000_003, "Kalanthes", BotCommand::Status, "", ""),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_is_a_valid_setup() {
        let config = config();
        assert!(trebuchet_discord::BotPolicy::create(Some(&config)).is_valid());
        assert!(checks(&config).iter().all(|c| c.status == trebuchet_discord::BotCheckStatus::Ok));
        assert!(config.file_path.as_os_str().is_empty(), "Sample settings have no file");
        assert_eq!(audit_entries().len(), 5);
    }
}
