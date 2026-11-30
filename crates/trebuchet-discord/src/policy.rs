//! An unchanging copy of the checked settings (port of `BotPolicy.cs`). The authorization only works on this copy: changes
//! in the settings apply when a new copy replaces it, and settings that are not valid give no copy at all (nobody is
//! allowed anything).

use crate::command::{BotCommand, bot_id};
use crate::config::{
    DiscordBotConfig, HARD_MAX_PAUSE_MINUTES, MAX_AVATAR_URL_LENGTH, MAX_BOT_USERNAME_LENGTH,
    MAX_COMMUNITY_LEAD_MINUTES, MAX_CRITICAL_LIMIT, MAX_IDENTITY_NAME_LENGTH, MAX_POSTPONE_CHOICES,
    MIN_BOT_USERNAME_LENGTH,
};
use crate::input_rules::{MAX_INSTANCE, is_control, sanitize_for_log};
use crate::token::redactor;
use crate::util::utf16_len;
use crate::webhook::contains_webhook;
use chrono::TimeDelta;
use std::collections::BTreeSet;
use std::fmt;
use unicode_segmentation::UnicodeSegmentation;

/// What is wrong with the settings (port of `BotConfigIssueKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotConfigIssueKind {
    /// No server (guild) ID.
    GuildMissing,
    /// No super admin.
    SuperAdminMissing,
    /// A number that is no Discord ID.
    InvalidId,
    /// No role: both the ID and the role are needed.
    NoRoles,
    /// The role @everyone (the ID of the server).
    EveryoneRole,
    /// A limit out of range.
    InvalidLimit,
    /// The postpone choices are not valid.
    InvalidPostponeChoices,
    /// An unknown command name.
    UnknownCommand,
    /// A link that is not an https link (the detail is the name of the field).
    InvalidUrl,
    /// A name Discord refuses for a webhook message or that carries a secret (the detail is the field).
    InvalidName,
    /// The name does not fit a bot account (2 to 32 characters) and the bot is to take it.
    BotNameLength,
}

impl fmt::Display for BotConfigIssueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// One problem of the settings (port of `BotConfigIssue`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotConfigIssue {
    /// What is wrong.
    pub kind: BotConfigIssueKind,
    /// IDs, numbers or the name of a field; never a secret.
    pub detail: String,
}

impl BotConfigIssue {
    fn new(kind: BotConfigIssueKind, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into() }
    }
}

/// The result of checking the settings (port of `BotPolicyResult`). A policy only exists for settings without any issue.
#[derive(Debug, Clone)]
pub struct BotPolicyResult {
    /// The policy, `None` when the settings are not valid.
    pub policy: Option<BotPolicy>,
    /// Everything that is wrong.
    pub issues: Vec<BotConfigIssue>,
}

impl BotPolicyResult {
    /// There is a policy (`IsValid`).
    pub fn is_valid(&self) -> bool {
        self.policy.is_some()
    }
}

/// The checked settings (port of `BotPolicy`).
#[derive(Debug, Clone, PartialEq)]
pub struct BotPolicy {
    /// The one server.
    pub guild_id: u64,
    /// The super admin.
    pub super_admin_user_id: u64,
    /// All users who may use the bot (with a role), the super admin included.
    pub user_ids: BTreeSet<u64>,
    /// The roles that may use the bot.
    pub role_ids: BTreeSet<u64>,
    /// Empty: every channel.
    pub channel_ids: BTreeSet<u64>,
    /// The audit channel, 0: none.
    pub audit_channel_id: u64,
    /// The name of the audit log (empty: the one of the webhook).
    pub audit_name: String,
    /// The picture of the audit log.
    pub audit_avatar_url: String,
    /// The community log is on.
    pub community_enabled: bool,
    /// The name of the community log.
    pub community_name: String,
    /// The picture of the community log.
    pub community_avatar_url: String,
    /// How long before a planned restart or stop the community is told.
    pub community_lead: TimeDelta,
    /// The bot account takes the name and picture of the community log.
    pub bot_takes_community_identity: bool,
    /// The mod update log is on.
    pub mod_updates_enabled: bool,
    /// The name of the mod update log.
    pub mod_updates_name: String,
    /// The picture of the mod update log.
    pub mod_updates_avatar_url: String,
    /// The commands switched on for the other users.
    pub enabled_commands: BTreeSet<BotCommand>,
    /// Wait between two commands of a user.
    pub cooldown: TimeDelta,
    /// Critical actions per server in the window.
    pub critical_limit: i32,
    /// The window of the critical limit.
    pub critical_window: TimeDelta,
    /// Refusals that lock a user out.
    pub lockout_attempts: i32,
    /// How long a lockout lasts.
    pub lockout_duration: TimeDelta,
    /// The longest postponement.
    pub max_pause: TimeDelta,
    /// Warning time before a restart or stop started from Discord.
    pub action_delay: TimeDelta,
    /// The offered minutes, distinct and in order.
    pub postpone_choices: Vec<i32>,
    /// "de" or "en".
    pub language: String,
    /// The managed instances (0 to 99), `None`: all of them.
    pub managed_instances: Option<BTreeSet<i32>>,
}

impl BotPolicy {
    /// The command is switched on for the other users (`IsCommandEnabled`).
    pub fn is_command_enabled(&self, command: BotCommand) -> bool {
        self.enabled_commands.contains(&command)
    }

    /// The bot manages this instance (`IsManaged`).
    pub fn is_managed(&self, instance: i32) -> bool {
        self.managed_instances.as_ref().is_none_or(|m| m.contains(&instance))
    }

    /// Checks the settings (`Create`). Settings that are missing give no policy.
    pub fn create(config: Option<&DiscordBotConfig>) -> BotPolicyResult {
        let Some(config) = config else {
            return BotPolicyResult {
                policy: None,
                issues: vec![BotConfigIssue::new(BotConfigIssueKind::GuildMissing, "")],
            };
        };
        let mut issues = Vec::new();
        use BotConfigIssueKind as K;

        if config.guild_id == 0 {
            issues.push(BotConfigIssue::new(K::GuildMissing, ""));
        } else {
            check_id(&mut issues, config.guild_id, "GuildId");
        }
        if config.super_admin_user_id == 0 {
            issues.push(BotConfigIssue::new(K::SuperAdminMissing, ""));
        } else {
            check_id(&mut issues, config.super_admin_user_id, "SuperAdminUserId");
        }
        for id in &config.allowed_user_ids {
            check_id(&mut issues, *id, "AllowedUserIds");
        }
        for id in &config.allowed_channel_ids {
            check_id(&mut issues, *id, "AllowedChannelIds");
        }
        if config.audit_channel_id != 0 {
            check_id(&mut issues, config.audit_channel_id, "AuditChannelId");
        }
        if config.allowed_role_ids.is_empty() {
            issues.push(BotConfigIssue::new(K::NoRoles, ""));
        }
        for id in &config.allowed_role_ids {
            check_id(&mut issues, *id, "AllowedRoleIds");
            // The role @everyone has the ID of the server and every member has it: it would allow everyone.
            if *id == config.guild_id {
                issues.push(BotConfigIssue::new(K::EveryoneRole, id.to_string()));
            }
        }

        check_limit(&mut issues, "CooldownSeconds", config.cooldown_seconds, 1, 300);
        check_limit(&mut issues, "CriticalLimit", config.critical_limit, 1, MAX_CRITICAL_LIMIT);
        check_limit(&mut issues, "CriticalWindowMinutes", config.critical_window_minutes, 1, 120);
        check_limit(&mut issues, "CommunityLeadMinutes", config.community_lead_minutes, 1, MAX_COMMUNITY_LEAD_MINUTES);
        check_avatar(&mut issues, "AuditAvatarUrl", &config.audit_avatar_url);
        check_avatar(&mut issues, "CommunityAvatarUrl", &config.community_avatar_url);
        check_avatar(&mut issues, "ModUpdatesAvatarUrl", &config.mod_updates_avatar_url);
        check_name(&mut issues, "AuditName", &config.audit_name);
        check_name(&mut issues, "CommunityName", &config.community_name);
        check_name(&mut issues, "ModUpdatesName", &config.mod_updates_name);
        // A bot account has a shorter name than a webhook message: only when the bot is to take it.
        if config.bot_takes_community_identity && !config.community_name.trim().is_empty() {
            let length = utf16_len(&clean_identity_name(&config.community_name));
            if !(MIN_BOT_USERNAME_LENGTH..=MAX_BOT_USERNAME_LENGTH).contains(&length) {
                issues.push(BotConfigIssue::new(K::BotNameLength, "CommunityName"));
            }
        }
        check_limit(&mut issues, "LockoutAttempts", config.lockout_attempts, 1, 50);
        check_limit(&mut issues, "LockoutMinutes", config.lockout_minutes, 1, HARD_MAX_PAUSE_MINUTES);
        check_limit(&mut issues, "ActionDelayMinutes", config.action_delay_minutes, 0, 60);
        check_limit(&mut issues, "MaxPauseMinutes", config.max_pause_minutes, 1, HARD_MAX_PAUSE_MINUTES);

        let choices: Vec<i32> = config.postpone_choices.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        if choices.is_empty()
            || choices.len() > MAX_POSTPONE_CHOICES
            || choices.iter().any(|x| *x < 1 || *x > config.max_pause_minutes)
        {
            let all: Vec<String> = config.postpone_choices.iter().map(i32::to_string).collect();
            issues.push(BotConfigIssue::new(K::InvalidPostponeChoices, all.join(",")));
        }
        for name in &config.enabled_commands {
            if BotCommand::from_name(name).is_none() {
                issues.push(BotConfigIssue::new(K::UnknownCommand, name.clone()));
            }
        }

        if !issues.is_empty() {
            return BotPolicyResult { policy: None, issues };
        }
        let policy = BotPolicy {
            guild_id: config.guild_id,
            super_admin_user_id: config.super_admin_user_id,
            user_ids: config.allowed_user_ids.iter().copied().chain([config.super_admin_user_id]).collect(),
            role_ids: config.allowed_role_ids.iter().copied().collect(),
            channel_ids: config.allowed_channel_ids.iter().copied().collect(),
            audit_channel_id: config.audit_channel_id,
            audit_name: clean_identity_name(&config.audit_name),
            audit_avatar_url: config.audit_avatar_url.trim().to_string(),
            community_enabled: config.community_enabled,
            community_name: clean_identity_name(&config.community_name),
            community_avatar_url: config.community_avatar_url.trim().to_string(),
            community_lead: TimeDelta::minutes(config.community_lead_minutes as i64),
            bot_takes_community_identity: config.bot_takes_community_identity,
            mod_updates_enabled: config.mod_updates_enabled,
            mod_updates_name: clean_identity_name(&config.mod_updates_name),
            mod_updates_avatar_url: config.mod_updates_avatar_url.trim().to_string(),
            enabled_commands: BotCommand::ALL.into_iter().filter(|c| config.is_enabled(*c)).collect(),
            cooldown: TimeDelta::seconds(config.cooldown_seconds as i64),
            critical_limit: config.critical_limit,
            critical_window: TimeDelta::minutes(config.critical_window_minutes as i64),
            lockout_attempts: config.lockout_attempts,
            lockout_duration: TimeDelta::minutes(config.lockout_minutes as i64),
            max_pause: TimeDelta::minutes(config.max_pause_minutes as i64),
            action_delay: TimeDelta::minutes(config.action_delay_minutes as i64),
            postpone_choices: choices,
            language: config.language.clone(),
            // Only instances a Discord option or button can name; never more than was chosen.
            managed_instances: config
                .managed_instances
                .as_ref()
                .map(|m| m.iter().copied().filter(|x| (0..=MAX_INSTANCE).contains(x)).collect()),
        };
        BotPolicyResult { policy: Some(policy), issues: Vec::new() }
    }
}

/// One clean line of at most 80 characters: the name a webhook message is sent under (`CleanIdentityName`). An emoji (a
/// cluster of several characters) is never split.
pub fn clean_identity_name(name: &str) -> String {
    let clean = sanitize_for_log(Some(name));
    if utf16_len(&clean) <= MAX_IDENTITY_NAME_LENGTH {
        return clean;
    }
    let mut end = 0;
    let mut units = 0;
    for (index, grapheme) in clean.grapheme_indices(true) {
        let next = units + utf16_len(grapheme);
        if next > MAX_IDENTITY_NAME_LENGTH {
            break;
        }
        units = next;
        end = index + grapheme.len();
    }
    clean[..end].trim_end().to_string()
}

const FORBIDDEN_NAME_PARTS: [&str; 2] = ["discord", "clyde"];

/// A token or a webhook link pasted into the wrong field is refused, not saved and not posted (`CheckName`). Both the
/// text as typed and the cleaned text (without invisible characters) are looked at.
fn check_name(issues: &mut Vec<BotConfigIssue>, field: &str, name: &str) {
    if name.trim().is_empty() {
        return;
    }
    for text in [name.to_string(), clean_identity_name(name)] {
        let lower = text.to_lowercase();
        if contains_secret(&text) || FORBIDDEN_NAME_PARTS.iter().any(|part| lower.contains(part)) {
            issues.push(BotConfigIssue::new(BotConfigIssueKind::InvalidName, field));
            return;
        }
    }
}

fn contains_secret(text: &str) -> bool {
    contains_webhook(Some(text)) || redactor::redact(Some(text)) != text
}

/// Only https, one clean link without user part or secret (`CheckAvatar`).
fn check_avatar(issues: &mut Vec<BotConfigIssue>, field: &str, url: &str) {
    if url.trim().is_empty() {
        return;
    }
    let text = url.trim();
    let valid = utf16_len(text) <= MAX_AVATAR_URL_LENGTH
        && !text.chars().any(|c| c.is_whitespace() || is_control(c))
        && url::Url::parse(text).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host_str().is_some_and(|h| !h.is_empty())
                && u.username().is_empty()
                && u.password().is_none()
        })
        && !contains_secret(text);
    if !valid {
        issues.push(BotConfigIssue::new(BotConfigIssueKind::InvalidUrl, field));
    }
}

fn check_id(issues: &mut Vec<BotConfigIssue>, id: u64, field: &str) {
    if !bot_id::is_valid(id) {
        issues.push(BotConfigIssue::new(BotConfigIssueKind::InvalidId, format!("{field}: {id}")));
    }
}

fn check_limit(issues: &mut Vec<BotConfigIssue>, field: &str, value: i32, min: i32, max: i32) {
    if value < min || value > max {
        issues.push(BotConfigIssue::new(BotConfigIssueKind::InvalidLimit, format!("{field}: {value} ({min}-{max})")));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const GUILD: u64 = 100_000_000_000_000_001;
    pub(crate) const SUPER_ADMIN: u64 = 200_000_000_000_000_001;
    pub(crate) const OPERATOR: u64 = 200_000_000_000_000_002;
    pub(crate) const STRANGER: u64 = 200_000_000_000_000_003;
    pub(crate) const ROLE: u64 = 300_000_000_000_000_001;
    pub(crate) const OTHER_ROLE: u64 = 300_000_000_000_000_002;
    pub(crate) const CHANNEL: u64 = 400_000_000_000_000_001;
    pub(crate) const OTHER_CHANNEL: u64 = 400_000_000_000_000_002;

    pub(crate) fn valid_config() -> DiscordBotConfig {
        let mut config = DiscordBotConfig { guild_id: GUILD, super_admin_user_id: SUPER_ADMIN, ..Default::default() };
        config.add_user(OPERATOR);
        config.add_role(ROLE);
        config
    }

    pub(crate) fn policy_of(config: &DiscordBotConfig) -> BotPolicy {
        let result = BotPolicy::create(Some(config));
        result.policy.unwrap_or_else(|| panic!("The settings of the check are not valid: {:?}", result.issues))
    }

    #[test]
    fn missing_or_wrong_settings_give_no_policy() {
        let empty = BotPolicy::create(Some(&DiscordBotConfig::default()));
        assert!(!empty.is_valid());
        for kind in
            [BotConfigIssueKind::GuildMissing, BotConfigIssueKind::SuperAdminMissing, BotConfigIssueKind::NoRoles]
        {
            assert!(empty.issues.iter().any(|x| x.kind == kind), "{kind}");
        }
        assert!(!BotPolicy::create(None).is_valid());
        let mut no_role = valid_config();
        no_role.allowed_role_ids.clear();
        assert!(!BotPolicy::create(Some(&no_role)).is_valid());
        let mut no_admin = valid_config();
        no_admin.super_admin_user_id = 0;
        assert!(!BotPolicy::create(Some(&no_admin)).is_valid());
        let mut no_guild = valid_config();
        no_guild.guild_id = 0;
        assert!(!BotPolicy::create(Some(&no_guild)).is_valid());
        let mut everyone = valid_config();
        everyone.allowed_role_ids.push(GUILD);
        assert!(BotPolicy::create(Some(&everyone)).issues.iter().any(|x| x.kind == BotConfigIssueKind::EveryoneRole));
        let mut small = valid_config();
        small.allowed_user_ids.push(12345);
        assert!(BotPolicy::create(Some(&small)).issues.iter().any(|x| x.kind == BotConfigIssueKind::InvalidId));
        let mut bad_channel = valid_config();
        bad_channel.allowed_channel_ids.push(7);
        assert!(!BotPolicy::create(Some(&bad_channel)).is_valid());
        let mut bad_audit = valid_config();
        bad_audit.audit_channel_id = 7;
        assert!(!BotPolicy::create(Some(&bad_audit)).is_valid());

        let mutations: Vec<fn(&mut DiscordBotConfig)> = vec![
            |c| c.cooldown_seconds = 0,
            |c| c.critical_limit = 0,
            |c| c.critical_window_minutes = 0,
            |c| c.lockout_attempts = 0,
            |c| c.lockout_minutes = 0,
            |c| c.max_pause_minutes = 0,
            |c| c.max_pause_minutes = HARD_MAX_PAUSE_MINUTES + 1,
            |c| c.action_delay_minutes = -1,
            |c| c.action_delay_minutes = 61,
            |c| c.postpone_choices = vec![],
            |c| c.postpone_choices = vec![0],
            |c| c.postpone_choices = vec![361],
            |c| c.postpone_choices = (1..=26).collect(),
            |c| c.enabled_commands.push("FormatDisk".into()),
            |c| c.enabled_commands.push("status".into()),
            |c| c.critical_limit = 51,
        ];
        for mutate in mutations {
            let mut config = valid_config();
            mutate(&mut config);
            assert!(!BotPolicy::create(Some(&config)).is_valid());
        }
        let mut fifty = valid_config();
        fifty.critical_limit = 50;
        assert!(BotPolicy::create(Some(&fifty)).is_valid());
    }

    #[test]
    fn defaults_of_a_valid_policy() {
        let policy = policy_of(&valid_config());
        for command in [BotCommand::Status, BotCommand::Postpone, BotCommand::Resume, BotCommand::SetChannel] {
            assert!(policy.is_command_enabled(command));
        }
        for command in [BotCommand::RestartNow, BotCommand::Stop, BotCommand::Start, BotCommand::Update] {
            assert!(!policy.is_command_enabled(command));
        }
        assert!(policy.user_ids.contains(&SUPER_ADMIN) && policy.user_ids.contains(&OPERATOR));
        assert_eq!(policy.postpone_choices, [15, 30, 60, 120, 180, 360]);
        assert_eq!(policy.action_delay, TimeDelta::minutes(5));
        assert!(policy.critical_limit == 10 && policy.critical_window == TimeDelta::minutes(10));
    }

    #[test]
    fn managed_instances_are_those_a_button_can_name() {
        let mut named = valid_config();
        named.managed_instances = Some(vec![2, -1, 100, 0, 2]);
        let policy = policy_of(&named);
        assert!(
            policy.is_managed(0)
                && policy.is_managed(2)
                && !policy.is_managed(1)
                && !policy.is_managed(100)
                && !policy.is_managed(-1)
        );
        let mut none = valid_config();
        none.managed_instances = Some(vec![]);
        let all = policy_of(&valid_config());
        assert!(all.managed_instances.is_none() && all.is_managed(0) && all.is_managed(99));
        assert!(!policy_of(&none).is_managed(0));
    }

    #[test]
    fn names_and_pictures_of_the_logs() {
        let mut config = valid_config();
        config.community_name = "My Discord Server".into();
        assert!(BotPolicy::create(Some(&config)).issues.iter().any(|x| x.kind == BotConfigIssueKind::InvalidName));
        config.community_name = "Dis\u{200B}cord".into();
        assert!(BotPolicy::create(Some(&config)).issues.iter().any(|x| x.kind == BotConfigIssueKind::InvalidName));
        config.community_name =
            "https://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheChecks_9876543210".into();
        assert!(!BotPolicy::create(Some(&config)).is_valid());
        config.community_name = "Exiles".into();
        config.community_avatar_url = "http://example.com/a.png".into();
        assert!(BotPolicy::create(Some(&config)).issues.iter().any(|x| x.kind == BotConfigIssueKind::InvalidUrl));
        config.community_avatar_url = "https://user:pw@example.com/a.png".into();
        assert!(!BotPolicy::create(Some(&config)).is_valid());
        config.community_avatar_url = " https://example.com/a.png ".into();
        let policy = policy_of(&config);
        assert_eq!(policy.community_avatar_url, "https://example.com/a.png");
        config.bot_takes_community_identity = true;
        config.community_name = "X".into();
        assert!(BotPolicy::create(Some(&config)).issues.iter().any(|x| x.kind == BotConfigIssueKind::BotNameLength));
        config.community_name = "y".repeat(40);
        assert!(!BotPolicy::create(Some(&config)).is_valid());
        config.bot_takes_community_identity = false;
        config.community_name = format!("{}🇩🇪", "n".repeat(78));
        assert_eq!(policy_of(&config).community_name, "n".repeat(78), "An emoji is never split");
    }
}
