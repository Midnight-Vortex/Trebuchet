//! The copy of the bot settings the panel edits (port of `DiscordBotSettingsEditor`). Nothing reaches the settings
//! before [`DiscordBotSettingsEditor::save`], and it writes nothing that [`BotPolicy`] does not accept. The admin
//! channel is not edited here: Discord sets it, the panel can only widen it back to every channel
//! ([`DiscordBotSettingsEditor::clear_admin_channel`]). No UI types: tested without egui.

use std::collections::BTreeSet;
use std::path::PathBuf;
use trebuchet_discord::command::{BotCommand, bot_id};
use trebuchet_discord::config::{
    DiscordBotConfig, HARD_MAX_PAUSE_MINUTES, MAX_COMMUNITY_LEAD_MINUTES, MAX_CRITICAL_LIMIT,
};
use trebuchet_discord::input_rules::MAX_INSTANCE;
use trebuchet_discord::policy::{BotConfigIssue, BotConfigIssueKind, BotPolicy};
use trebuchet_discord::token::normalize_token;

/// Outcome of an ID typed into the panel: a user, a role, the super admin (`BotIdInputResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotIdInputResult {
    Added,
    /// Not 17 to 20 digits.
    Invalid,
    /// Already on the list (or the super admin itself).
    Duplicate,
    /// A role with the ID of the server: the role @everyone that every member has.
    EveryoneRole,
    /// The bot token was pasted into an ID field: the field is cleared, the token never shown.
    LooksLikeToken,
}

/// Range of a limit, the same that [`BotPolicy`] accepts (`BotLimitRange`; a test makes sure they agree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotLimitRange {
    pub min: i32,
    pub max: i32,
}

/// The ranges of the limits (`DiscordBotLimits`).
pub mod limits {
    use super::*;

    pub const COOLDOWN: BotLimitRange = BotLimitRange { min: 1, max: 300 };
    pub const CRITICAL_LIMIT: BotLimitRange = BotLimitRange { min: 1, max: MAX_CRITICAL_LIMIT };
    pub const CRITICAL_WINDOW: BotLimitRange = BotLimitRange { min: 1, max: 120 };
    pub const LOCKOUT_ATTEMPTS: BotLimitRange = BotLimitRange { min: 1, max: 50 };
    pub const LOCKOUT_MINUTES: BotLimitRange = BotLimitRange { min: 1, max: HARD_MAX_PAUSE_MINUTES };
    pub const ACTION_DELAY: BotLimitRange = BotLimitRange { min: 0, max: 60 };
    pub const MAX_PAUSE: BotLimitRange = BotLimitRange { min: 1, max: HARD_MAX_PAUSE_MINUTES };
    pub const COMMUNITY_LEAD: BotLimitRange = BotLimitRange { min: 1, max: MAX_COMMUNITY_LEAD_MINUTES };
}

/// Field names as [`BotPolicy`] uses them in the details of its issues.
pub const GUILD_ID_FIELD: &str = "GuildId";
pub const AUDIT_CHANNEL_ID_FIELD: &str = "AuditChannelId";

const CHOICE_SEPARATORS: [char; 4] = [',', ';', ' ', '\t'];

/// The settings as they would be saved (not connected to the file), and everything that is wrong with them
/// (`DiscordBotSettingsCheck`).
#[derive(Debug, Clone)]
pub struct SettingsCheck {
    pub candidate: DiscordBotConfig,
    pub issues: Vec<BotConfigIssue>,
}

impl SettingsCheck {
    pub fn is_valid(&self) -> bool {
        self.issues.is_empty()
    }
}

/// The edits as values, to tell whether anything differs from what was loaded. Lists as text, typed values trimmed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Snapshot {
    auto_start: bool,
    language: String,
    guild: String,
    super_admin: u64,
    audit_channel: String,
    users: Vec<u64>,
    roles: Vec<u64>,
    commands: Vec<BotCommand>,
    managed: Option<Vec<i32>>,
    limits: [i32; 7],
    choices: String,
    clear_channel: bool,
    audit_name: String,
    audit_avatar: String,
    community_enabled: bool,
    community_name: String,
    community_avatar: String,
    community_lead: i32,
    bot_takes_identity: bool,
    mod_updates_enabled: bool,
    mod_updates_name: String,
    mod_updates_avatar: String,
}

/// The copy of the bot settings the panel edits (`DiscordBotSettingsEditor`).
#[derive(Debug, Clone)]
pub struct DiscordBotSettingsEditor {
    pub auto_start: bool,
    pub language: String,
    pub cooldown_seconds: i32,
    pub critical_limit: i32,
    pub critical_window_minutes: i32,
    pub lockout_attempts: i32,
    pub lockout_minutes: i32,
    pub max_pause_minutes: i32,
    pub action_delay_minutes: i32,
    /// The minutes offered when postponing, as typed: "15, 30, 60".
    pub postpone_choices_text: String,
    /// The name and picture the audit log is written under (through its webhook), as typed. Empty: the ones of the
    /// webhook.
    pub audit_name: String,
    pub audit_avatar_url: String,
    /// The community log (what the players read) is on.
    pub community_enabled: bool,
    pub community_name: String,
    pub community_avatar_url: String,
    pub community_lead_minutes: i32,
    /// The bot account itself takes the name and picture of the community log.
    pub bot_takes_community_identity: bool,
    /// The mod update log is on, with its name and picture as typed.
    pub mod_updates_enabled: bool,
    pub mod_updates_name: String,
    pub mod_updates_avatar_url: String,
    super_admin_user_id: u64,
    guild_id_text: String,
    audit_channel_id_text: String,
    users: Vec<u64>,
    roles: Vec<u64>,
    commands: BTreeSet<BotCommand>,
    /// The servers the bot manages. Not chosen yet (`None` in the settings): all of them.
    managed: BTreeSet<i32>,
    managed_chosen: bool,
    admin_channels: Vec<u64>,
    clear_admin_channel_pending: bool,
    loaded: Snapshot,
}

impl Default for DiscordBotSettingsEditor {
    fn default() -> Self {
        let mut editor = Self {
            auto_start: false,
            language: "de".into(),
            cooldown_seconds: 0,
            critical_limit: 0,
            critical_window_minutes: 0,
            lockout_attempts: 0,
            lockout_minutes: 0,
            max_pause_minutes: 0,
            action_delay_minutes: 0,
            postpone_choices_text: String::new(),
            audit_name: String::new(),
            audit_avatar_url: String::new(),
            community_enabled: false,
            community_name: String::new(),
            community_avatar_url: String::new(),
            community_lead_minutes: 0,
            bot_takes_community_identity: false,
            mod_updates_enabled: false,
            mod_updates_name: String::new(),
            mod_updates_avatar_url: String::new(),
            super_admin_user_id: 0,
            guild_id_text: String::new(),
            audit_channel_id_text: String::new(),
            users: Vec::new(),
            roles: Vec::new(),
            commands: BTreeSet::new(),
            managed: BTreeSet::new(),
            managed_chosen: false,
            admin_channels: Vec::new(),
            clear_admin_channel_pending: false,
            loaded: Snapshot::default(),
        };
        editor.loaded = editor.capture();
        editor
    }
}

impl DiscordBotSettingsEditor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn super_admin_user_id(&self) -> u64 {
        self.super_admin_user_id
    }

    /// The server ID as typed. Empty: none.
    pub fn guild_id_text(&self) -> &str {
        &self.guild_id_text
    }

    /// The audit channel ID as typed. Empty: none.
    pub fn audit_channel_id_text(&self) -> &str {
        &self.audit_channel_id_text
    }

    /// Allowed users besides the super admin (the super admin may be on it too, it can not be removed).
    pub fn user_ids(&self) -> &[u64] {
        &self.users
    }

    pub fn role_ids(&self) -> &[u64] {
        &self.roles
    }

    /// The channels the bot answers in, as the settings hold them. Empty: every channel.
    pub fn admin_channel_ids(&self) -> &[u64] {
        &self.admin_channels
    }

    /// The admin channel is dropped (every channel again) with the next save.
    pub fn clear_admin_channel_pending(&self) -> bool {
        self.clear_admin_channel_pending
    }

    /// The edits differ from what the settings file holds.
    pub fn is_dirty(&self) -> bool {
        self.capture() != self.loaded
    }

    /// Takes the values of the settings, dropping every edit (`Load`).
    pub fn load(&mut self, config: &DiscordBotConfig) {
        self.auto_start = config.auto_start;
        self.language = config.language.clone();
        self.guild_id_text = format_id(config.guild_id);
        self.super_admin_user_id = config.super_admin_user_id;
        self.audit_channel_id_text = format_id(config.audit_channel_id);
        self.users = distinct(&config.allowed_user_ids);
        self.roles = distinct(&config.allowed_role_ids);
        self.commands = BotCommand::ALL.into_iter().filter(|c| config.is_enabled(*c)).collect();
        self.managed_chosen = config.managed_instances.is_some();
        self.managed = config.managed_instances.iter().flatten().copied().collect();
        self.cooldown_seconds = config.cooldown_seconds;
        self.critical_limit = config.critical_limit;
        self.critical_window_minutes = config.critical_window_minutes;
        self.lockout_attempts = config.lockout_attempts;
        self.lockout_minutes = config.lockout_minutes;
        self.max_pause_minutes = config.max_pause_minutes;
        self.action_delay_minutes = config.action_delay_minutes;
        self.postpone_choices_text = join_choices(&config.postpone_choices);
        self.audit_name = config.audit_name.clone();
        self.audit_avatar_url = config.audit_avatar_url.clone();
        self.community_enabled = config.community_enabled;
        self.community_name = config.community_name.clone();
        self.community_avatar_url = config.community_avatar_url.clone();
        self.community_lead_minutes = config.community_lead_minutes;
        self.bot_takes_community_identity = config.bot_takes_community_identity;
        self.mod_updates_enabled = config.mod_updates_enabled;
        self.mod_updates_name = config.mod_updates_name.clone();
        self.mod_updates_avatar_url = config.mod_updates_avatar_url.clone();
        self.clear_admin_channel_pending = false;
        self.admin_channels = config.allowed_channel_ids.clone();
        self.loaded = self.capture();
    }

    /// The bot may have set the admin channel meanwhile: show it, keep every other edit (`RefreshAdminChannels`).
    pub fn refresh_admin_channels(&mut self, config: &DiscordBotConfig) {
        if self.admin_channels != config.allowed_channel_ids {
            self.admin_channels = config.allowed_channel_ids.clone();
        }
    }

    /// False when the text looks like the bot token: it is not kept (`SetGuildIdText`).
    pub fn set_guild_id_text(&mut self, text: &str) -> bool {
        set_id_text(&mut self.guild_id_text, text)
    }

    /// False when the text looks like the bot token: it is not kept (`SetAuditChannelIdText`).
    pub fn set_audit_channel_id_text(&mut self, text: &str) -> bool {
        set_id_text(&mut self.audit_channel_id_text, text)
    }

    pub fn is_command_enabled(&self, command: BotCommand) -> bool {
        self.commands.contains(&command)
    }

    pub fn set_command_enabled(&mut self, command: BotCommand, enabled: bool) {
        if enabled {
            self.commands.insert(command);
        } else {
            self.commands.remove(&command);
        }
    }

    /// Whether the bot manages the server instance. Until a choice is made every instance is managed.
    pub fn is_instance_managed(&self, instance: i32) -> bool {
        !self.managed_chosen || self.managed.contains(&instance)
    }

    /// `instance_count`: the instances there are; the first choice starts from "all of them".
    pub fn set_instance_managed(&mut self, instance: i32, managed: bool, instance_count: usize) {
        if !(0..=MAX_INSTANCE).contains(&instance) {
            return;
        }
        if !self.managed_chosen {
            let all = instance_count.min(MAX_INSTANCE as usize + 1) as i32;
            self.managed.extend(0..all);
            self.managed_chosen = true;
        }
        if managed {
            self.managed.insert(instance);
        } else {
            self.managed.remove(&instance);
        }
    }

    /// Back to every channel. Discord commands can only narrow the channels, this is the only way back.
    pub fn clear_admin_channel(&mut self) {
        if !self.admin_channels.is_empty() {
            self.clear_admin_channel_pending = true;
        }
    }

    pub fn try_add_user(&mut self, text: &str) -> BotIdInputResult {
        let id = match parse_id(text) {
            Ok(id) => id,
            Err(result) => return result,
        };
        if id == self.super_admin_user_id || self.users.contains(&id) {
            return BotIdInputResult::Duplicate;
        }
        self.users.push(id);
        BotIdInputResult::Added
    }

    /// False for the super admin: that user can not be removed (like `DiscordBotConfig::remove_user`).
    pub fn remove_user(&mut self, id: u64) -> bool {
        if id == self.super_admin_user_id {
            return false;
        }
        remove(&mut self.users, id)
    }

    pub fn try_add_role(&mut self, text: &str) -> BotIdInputResult {
        let id = match parse_id(text) {
            Ok(id) => id,
            Err(result) => return result,
        };
        // The role @everyone has the ID of the server and every member has it.
        if bot_id::try_parse(Some(self.guild_id_text.trim())) == Some(id) {
            return BotIdInputResult::EveryoneRole;
        }
        if self.roles.contains(&id) {
            return BotIdInputResult::Duplicate;
        }
        self.roles.push(id);
        BotIdInputResult::Added
    }

    pub fn remove_role(&mut self, id: u64) -> bool {
        remove(&mut self.roles, id)
    }

    /// Checks an ID for the super admin without setting it: the panel asks for a confirmation first
    /// (`CheckSuperAdmin`).
    pub fn check_super_admin(&self, text: &str) -> Result<u64, BotIdInputResult> {
        let id = parse_id(text)?;
        if id == self.super_admin_user_id { Err(BotIdInputResult::Duplicate) } else { Ok(id) }
    }

    /// The super admin can only be replaced, never removed (`SetSuperAdmin`).
    pub fn set_super_admin(&mut self, id: u64) -> bool {
        if !bot_id::is_valid(id) {
            return false;
        }
        self.super_admin_user_id = id;
        true
    }

    /// The settings as they would be saved, and everything that is wrong with them (`Validate`).
    pub fn validate(&self, current: &DiscordBotConfig) -> SettingsCheck {
        // A detached copy (no file): saving it by mistake fails instead of overwriting the settings.
        let mut candidate = current.clone();
        candidate.file_path = PathBuf::new();
        let mut issues = Vec::new();

        let guild_typed = !self.guild_id_text.trim().is_empty();
        let guild = bot_id::try_parse(Some(self.guild_id_text.trim()));
        // Only the name of the field: what was typed is not repeated (it could be a pasted secret).
        if guild_typed && guild.is_none() {
            issues.push(issue(BotConfigIssueKind::InvalidId, GUILD_ID_FIELD));
        }
        let audit = bot_id::try_parse(Some(self.audit_channel_id_text.trim()));
        if !self.audit_channel_id_text.trim().is_empty() && audit.is_none() {
            issues.push(issue(BotConfigIssueKind::InvalidId, AUDIT_CHANNEL_ID_FIELD));
        }
        let choices = try_parse_choices(&self.postpone_choices_text);
        if choices.is_none() {
            issues.push(issue(BotConfigIssueKind::InvalidPostponeChoices, ""));
        }

        candidate.auto_start = self.auto_start;
        candidate.language = self.language.clone();
        candidate.guild_id = guild.unwrap_or(0);
        candidate.super_admin_user_id = self.super_admin_user_id;
        candidate.audit_channel_id = audit.unwrap_or(0);
        candidate.allowed_user_ids = self.users.clone();
        candidate.allowed_role_ids = self.roles.clone();
        candidate.enabled_commands = self.commands.iter().map(|c| c.name().to_string()).collect();
        candidate.managed_instances = self.managed_chosen.then(|| self.managed.iter().copied().collect());
        candidate.cooldown_seconds = self.cooldown_seconds;
        candidate.critical_limit = self.critical_limit;
        candidate.critical_window_minutes = self.critical_window_minutes;
        candidate.lockout_attempts = self.lockout_attempts;
        candidate.lockout_minutes = self.lockout_minutes;
        candidate.max_pause_minutes = self.max_pause_minutes;
        candidate.action_delay_minutes = self.action_delay_minutes;
        candidate.audit_name = self.audit_name.trim().to_string();
        candidate.audit_avatar_url = self.audit_avatar_url.trim().to_string();
        candidate.community_enabled = self.community_enabled;
        candidate.community_name = self.community_name.trim().to_string();
        candidate.community_avatar_url = self.community_avatar_url.trim().to_string();
        candidate.community_lead_minutes = self.community_lead_minutes;
        candidate.bot_takes_community_identity = self.bot_takes_community_identity;
        candidate.mod_updates_enabled = self.mod_updates_enabled;
        candidate.mod_updates_name = self.mod_updates_name.trim().to_string();
        candidate.mod_updates_avatar_url = self.mod_updates_avatar_url.trim().to_string();
        if let Some(choices) = &choices {
            candidate.postpone_choices = choices.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        }
        if self.clear_admin_channel_pending {
            candidate.allowed_channel_ids.clear();
        }

        for found in BotPolicy::create(Some(&candidate)).issues {
            // Already reported as not readable above: "missing" would only repeat it.
            if found.kind == BotConfigIssueKind::GuildMissing && guild_typed {
                continue;
            }
            if found.kind == BotConfigIssueKind::InvalidPostponeChoices && choices.is_none() {
                continue;
            }
            issues.push(found);
        }
        SettingsCheck { candidate, issues }
    }

    /// Writes the edits into the settings and saves them with `write`, only when everything is valid (`Save`). On
    /// any issue or error the settings stay as they were. The caller holds the lock of the settings the bot shares
    /// for the whole call, so the check, the copy and the write never interleave with the bot.
    ///
    /// Returns the issues that prevented the save (empty: saved), or the error of `write`.
    pub fn save(
        &mut self,
        current: &mut DiscordBotConfig,
        write: impl FnOnce(&DiscordBotConfig) -> Result<(), String>,
    ) -> Result<Vec<BotConfigIssue>, String> {
        let check = self.validate(current);
        if !check.is_valid() {
            return Ok(check.issues);
        }
        // The status messages belong to the old server. The admin channel stays (an empty list would mean "every
        // channel"): commands are refused for the wrong channel until the channel command is run on the new server or
        // the channel is cleared here.
        let guild_changed = current.guild_id != 0 && check.candidate.guild_id != current.guild_id;
        let before = current.clone();
        copy_editable(&check.candidate, current, self.clear_admin_channel_pending);
        if guild_changed {
            current.status_message_ids.clear();
        }
        // What is really saved is checked once more (the bot owns the admin channel and the status messages).
        let last = BotPolicy::create(Some(current));
        if !last.is_valid() {
            *current = before;
            return Ok(last.issues);
        }
        if let Err(error) = write(current) {
            *current = before;
            return Err(error);
        }
        self.load(current);
        Ok(Vec::new())
    }

    fn capture(&self) -> Snapshot {
        Snapshot {
            auto_start: self.auto_start,
            language: self.language.clone(),
            guild: self.guild_id_text.trim().to_string(),
            super_admin: self.super_admin_user_id,
            audit_channel: self.audit_channel_id_text.trim().to_string(),
            users: self.users.clone(),
            roles: self.roles.clone(),
            commands: self.commands.iter().copied().collect(),
            managed: self.managed_chosen.then(|| self.managed.iter().copied().collect()),
            limits: [
                self.cooldown_seconds,
                self.critical_limit,
                self.critical_window_minutes,
                self.lockout_attempts,
                self.lockout_minutes,
                self.max_pause_minutes,
                self.action_delay_minutes,
            ],
            choices: normalize_choices(&self.postpone_choices_text),
            clear_channel: self.clear_admin_channel_pending,
            audit_name: self.audit_name.trim().to_string(),
            audit_avatar: self.audit_avatar_url.trim().to_string(),
            community_enabled: self.community_enabled,
            community_name: self.community_name.trim().to_string(),
            community_avatar: self.community_avatar_url.trim().to_string(),
            community_lead: self.community_lead_minutes,
            bot_takes_identity: self.bot_takes_community_identity,
            mod_updates_enabled: self.mod_updates_enabled,
            mod_updates_name: self.mod_updates_name.trim().to_string(),
            mod_updates_avatar: self.mod_updates_avatar_url.trim().to_string(),
        }
    }
}

/// Digits only, 17 to 20 of them. A pasted token is recognized so the panel can clear it at once (`ParseId`).
pub fn parse_id(text: &str) -> Result<u64, BotIdInputResult> {
    let trimmed = text.trim();
    if normalize_token(Some(trimmed)).is_some() {
        return Err(BotIdInputResult::LooksLikeToken);
    }
    bot_id::try_parse(Some(trimmed)).ok_or(BotIdInputResult::Invalid)
}

/// Whole minutes separated by commas or spaces; `None` when anything else is in the text (`TryParseChoices`).
pub fn try_parse_choices(text: &str) -> Option<Vec<i32>> {
    let mut choices = Vec::new();
    for part in text.split(CHOICE_SEPARATORS).filter(|p| !p.is_empty()) {
        if part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        choices.push(part.parse().ok()?);
    }
    Some(choices)
}

/// The choices as the settings file shows them: "15, 30, 60".
pub fn join_choices(choices: &[i32]) -> String {
    choices.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
}

/// An ID as the panel shows it; empty for none (`SavedId`, `FormatId`).
pub fn format_id(id: u64) -> String {
    if id == 0 { String::new() } else { id.to_string() }
}

fn normalize_choices(text: &str) -> String {
    match try_parse_choices(text) {
        Some(choices) => choices.iter().map(i32::to_string).collect::<Vec<_>>().join(","),
        None => text.trim().to_string(),
    }
}

fn set_id_text(field: &mut String, text: &str) -> bool {
    if normalize_token(Some(text.trim())).is_some() {
        field.clear();
        return false;
    }
    text.clone_into(field);
    true
}

fn issue(kind: BotConfigIssueKind, detail: &str) -> BotConfigIssue {
    BotConfigIssue { kind, detail: detail.to_string() }
}

fn distinct(ids: &[u64]) -> Vec<u64> {
    let mut seen = BTreeSet::new();
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

fn remove(list: &mut Vec<u64>, id: u64) -> bool {
    let before = list.len();
    list.retain(|x| *x != id);
    list.len() != before
}

/// What the panel edits; the status messages belong to the bot, the channels change only when the panel widened them.
fn copy_editable(from: &DiscordBotConfig, to: &mut DiscordBotConfig, channels: bool) {
    to.auto_start = from.auto_start;
    to.language = from.language.clone();
    to.guild_id = from.guild_id;
    to.super_admin_user_id = from.super_admin_user_id;
    to.audit_channel_id = from.audit_channel_id;
    to.allowed_user_ids = from.allowed_user_ids.clone();
    to.allowed_role_ids = from.allowed_role_ids.clone();
    to.enabled_commands = from.enabled_commands.clone();
    to.managed_instances = from.managed_instances.clone();
    to.cooldown_seconds = from.cooldown_seconds;
    to.critical_limit = from.critical_limit;
    to.critical_window_minutes = from.critical_window_minutes;
    to.limits_version = from.limits_version;
    to.lockout_attempts = from.lockout_attempts;
    to.lockout_minutes = from.lockout_minutes;
    to.max_pause_minutes = from.max_pause_minutes;
    to.action_delay_minutes = from.action_delay_minutes;
    to.audit_name = from.audit_name.clone();
    to.audit_avatar_url = from.audit_avatar_url.clone();
    to.community_enabled = from.community_enabled;
    to.community_name = from.community_name.clone();
    to.community_avatar_url = from.community_avatar_url.clone();
    to.community_lead_minutes = from.community_lead_minutes;
    to.bot_takes_community_identity = from.bot_takes_community_identity;
    to.mod_updates_enabled = from.mod_updates_enabled;
    to.mod_updates_name = from.mod_updates_name.clone();
    to.mod_updates_avatar_url = from.mod_updates_avatar_url.clone();
    to.postpone_choices = from.postpone_choices.clone();
    if channels {
        to.allowed_channel_ids = from.allowed_channel_ids.clone();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::i18n::Lang;
    use crate::panels::discord_bot::texts;
    use std::path::Path;

    pub const GUILD: u64 = 100_000_000_000_000_001;
    pub const ADMIN: u64 = 200_000_000_000_000_001;
    pub const USER: u64 = 200_000_000_000_000_002;
    pub const ROLE: u64 = 300_000_000_000_000_001;
    pub const CHANNEL: u64 = 400_000_000_000_000_001;

    /// Made up, put together at run time so secret scanners do not take the source for a real token.
    pub fn sample_token() -> String {
        let suffix = format!("{:08x}", std::process::id() ^ 0x5a5a_5a5a);
        ["MTIzNDU2Nzg5MDEyMzQ1Njc4", "GabcDE", &format!("abcdefghijklmnopqrstuvwxyz0123456789ABCD{suffix}")].join(".")
    }

    pub fn valid_config(path: &Path) -> DiscordBotConfig {
        let mut config = DiscordBotConfig::create(path);
        config.guild_id = GUILD;
        config.super_admin_user_id = ADMIN;
        config.allowed_user_ids = vec![USER];
        config.allowed_role_ids = vec![ROLE];
        config
    }

    fn json(config: &DiscordBotConfig) -> String {
        config.to_json()
    }

    fn write_file(config: &DiscordBotConfig) -> Result<(), String> {
        config.save().map_err(|e| e.to_string())
    }

    fn save(editor: &mut DiscordBotSettingsEditor, config: &mut DiscordBotConfig) -> Vec<BotConfigIssue> {
        editor.save(config, write_file).expect("written")
    }

    fn kinds(issues: &[BotConfigIssue]) -> Vec<BotConfigIssueKind> {
        issues.iter().map(|x| x.kind).collect()
    }

    #[test]
    fn nothing_incomplete_is_saved_and_complete_settings_are() {
        let root = tempfile::tempdir().unwrap();
        let fresh_path = root.path().join("fresh.json");
        let mut fresh = DiscordBotConfig::create(&fresh_path);
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&fresh);
        assert!(!editor.is_dirty(), "Freshly loaded settings have no edits");
        let found = kinds(&editor.validate(&fresh).issues);
        assert!(
            found.contains(&BotConfigIssueKind::GuildMissing)
                && found.contains(&BotConfigIssueKind::SuperAdminMissing)
                && found.contains(&BotConfigIssueKind::NoRoles),
            "Missing server, super admin and roles are reported"
        );
        editor.auto_start = true;
        assert!(editor.is_dirty(), "An edit is visible as unsaved");
        assert!(
            !save(&mut editor, &mut fresh).is_empty() && !fresh_path.exists() && !fresh.auto_start,
            "Incomplete settings are not saved, not even the parts that are fine"
        );

        assert!(editor.set_guild_id_text(&format!(" {GUILD} ")), "A server ID is taken");
        assert!(editor.set_super_admin(ADMIN), "A super admin is set");
        assert_eq!(editor.try_add_role(&ROLE.to_string()), BotIdInputResult::Added);
        assert!(editor.validate(&fresh).is_valid(), "Complete settings are valid");
        assert!(save(&mut editor, &mut fresh).is_empty() && fresh_path.exists() && !editor.is_dirty());
        let reread = DiscordBotConfig::load_strict(&fresh_path).unwrap();
        assert!(
            reread.guild_id == GUILD
                && reread.super_admin_user_id == ADMIN
                && reread.allowed_role_ids == [ROLE]
                && reread.auto_start,
            "The saved file holds the edits"
        );
        assert!(BotPolicy::create(Some(&reread)).is_valid(), "What was saved is a valid policy");
    }

    #[test]
    fn ids_are_checked_and_the_super_admin_stays() {
        let root = tempfile::tempdir().unwrap();
        let config = valid_config(&root.path().join("ids.json"));
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        for bad in [
            "",
            "   ",
            "123",
            "-100000000000000001",
            "+100000000000000001",
            "1000000000000000001x",
            "100000000000000000000",
            "１００００００００００００００００１",
            "100000000000000001 2",
            "abc",
        ] {
            assert_eq!(editor.try_add_user(bad), BotIdInputResult::Invalid, "'{bad}' is not a user ID");
        }
        assert_eq!(editor.try_add_user("10000000000000000"), BotIdInputResult::Added, "17 digits are an ID");
        assert_eq!(editor.try_add_user("18446744073709551615"), BotIdInputResult::Added, "20 digits are an ID");
        assert_eq!(editor.try_add_user(&USER.to_string()), BotIdInputResult::Duplicate);
        assert_eq!(editor.try_add_user(&ADMIN.to_string()), BotIdInputResult::Duplicate, "The super admin is there");
        assert_eq!(editor.user_ids().len(), 3, "Only valid IDs reached the list");

        assert!(!editor.remove_user(ADMIN) && editor.super_admin_user_id() == ADMIN, "The super admin stays");
        assert!(editor.remove_user(USER) && !editor.user_ids().contains(&USER), "Another user can be removed");
        assert_eq!(editor.check_super_admin(&ADMIN.to_string()), Err(BotIdInputResult::Duplicate));
        assert!(editor.check_super_admin("12") == Err(BotIdInputResult::Invalid) && !editor.set_super_admin(12));
        assert!(
            editor.check_super_admin(&USER.to_string()) == Ok(USER) && editor.super_admin_user_id() == ADMIN,
            "Checking a new super admin does not set it yet (the panel asks first)"
        );

        let token = sample_token();
        assert!(
            editor.try_add_user(&token) == BotIdInputResult::LooksLikeToken
                && editor.try_add_role(&format!("Bot {token}")) == BotIdInputResult::LooksLikeToken
                && editor.check_super_admin(&token) == Err(BotIdInputResult::LooksLikeToken),
            "A pasted token is recognized"
        );
        assert!(
            !editor.set_guild_id_text(&token)
                && editor.guild_id_text().is_empty()
                && !editor.set_audit_channel_id_text(&token)
                && editor.audit_channel_id_text().is_empty(),
            "A token typed into an ID field is not kept"
        );
        let issues = editor.validate(&config).issues;
        assert!(
            issues.iter().all(|x| !x.detail.contains(&token) && !texts::issue(Lang::En, x).contains(&token)),
            "No issue repeats a token"
        );
    }

    #[test]
    fn the_role_everyone_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let config = valid_config(&root.path().join("ids.json"));
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        assert!(editor.try_add_role(&GUILD.to_string()) == BotIdInputResult::EveryoneRole);
        assert!(!editor.role_ids().contains(&GUILD), "@everyone is refused");

        let mut everyone_config = DiscordBotConfig::create(root.path().join("everyone.json"));
        let mut other = DiscordBotSettingsEditor::new();
        other.load(&everyone_config);
        other.set_super_admin(ADMIN);
        assert_eq!(other.try_add_role(&GUILD.to_string()), BotIdInputResult::Added, "Not recognized without a server");
        other.set_guild_id_text(&GUILD.to_string());
        let everyone = save(&mut other, &mut everyone_config);
        assert!(
            everyone.iter().any(|x| x.kind == BotConfigIssueKind::EveryoneRole)
                && everyone_config.guild_id == 0
                && !everyone_config.file_path.exists(),
            "Saving refuses @everyone that came in before the server ID"
        );
    }

    #[test]
    fn typed_text_that_is_no_id_is_named_by_its_field() {
        let root = tempfile::tempdir().unwrap();
        let config = valid_config(&root.path().join("ids.json"));
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        editor.set_guild_id_text("abc");
        editor.set_audit_channel_id_text("12");
        let issues = editor.validate(&config).issues;
        assert!(
            issues.iter().filter(|x| x.kind == BotConfigIssueKind::InvalidId).count() == 2
                && issues.iter().all(|x| x.kind != BotConfigIssueKind::GuildMissing),
            "An unreadable server ID is reported once, as not valid"
        );
        let l = Lang::En;
        assert!(issues.iter().all(|x| !texts::issue(l, x).contains("abc")), "Typed text is not repeated");
        assert!(
            issues.iter().any(|x| texts::issue(l, x).contains(l.tr("DiscordBotGuild")))
                && issues.iter().any(|x| texts::issue(l, x).contains(l.tr("DiscordBotAuditChannel"))),
            "Issues name the field as the panel shows it"
        );
        editor.set_audit_channel_id_text("");
        editor.set_guild_id_text(&GUILD.to_string());
        assert!(editor.validate(&config).is_valid(), "An empty audit channel means none");
    }

    #[test]
    fn a_refused_save_changes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("ids.json");
        let mut config = valid_config(&path);
        config.save().unwrap();
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        let before = json(&config);
        let file_before = std::fs::read_to_string(&path).unwrap();
        editor.cooldown_seconds = 0;
        editor.set_command_enabled(BotCommand::RestartNow, true);
        assert!(save(&mut editor, &mut config).iter().any(|x| x.kind == BotConfigIssueKind::InvalidLimit));
        assert!(
            json(&config) == before
                && std::fs::read_to_string(&path).unwrap() == file_before
                && !config.is_enabled(BotCommand::RestartNow),
            "A refused save changes neither the settings nor the file"
        );
        assert!(editor.is_dirty(), "Refused edits stay as unsaved edits");
        editor.load(&config);
        assert!(!editor.is_dirty() && editor.cooldown_seconds == config.cooldown_seconds, "Revert drops the edits");

        // Commands: switched per command, unknown names from the file are dropped on save.
        config.enabled_commands.push("Kill".into());
        editor.load(&config);
        assert!(editor.validate(&config).is_valid(), "Unknown command names of the file are not taken over");
        editor.set_command_enabled(BotCommand::Stop, true);
        editor.set_command_enabled(BotCommand::Status, false);
        assert!(
            save(&mut editor, &mut config).is_empty()
                && config.is_enabled(BotCommand::Stop)
                && !config.is_enabled(BotCommand::Status)
                && !config.enabled_commands.iter().any(|c| c == "Kill"),
            "Commands are switched on and off by saving"
        );

        // A failing write leaves the settings in memory as they were.
        let mut detached = valid_config(Path::new(""));
        let detached_before = json(&detached);
        editor.load(&detached);
        editor.lockout_minutes = 99;
        let result = editor.save(&mut detached, |_| Err("no disk".into()));
        assert!(result.is_err() && json(&detached) == detached_before, "The settings in memory are restored");
    }

    #[test]
    fn managed_servers_start_from_all_of_them() {
        let root = tempfile::tempdir().unwrap();
        let mut config = valid_config(&root.path().join("servers.json"));
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        assert!(config.managed_instances.is_none() && editor.is_instance_managed(0) && editor.is_instance_managed(2));
        assert!(!editor.is_dirty(), "Without a choice every server is managed");
        editor.set_instance_managed(1, false, 3);
        assert!(
            editor.is_dirty()
                && editor.is_instance_managed(0)
                && !editor.is_instance_managed(1)
                && editor.is_instance_managed(2),
            "The first choice starts from all servers and takes one away"
        );
        editor.set_instance_managed(1, true, 3);
        assert!(editor.is_dirty(), "Ticking everything again is still a choice");
        editor.set_instance_managed(1, false, 3);
        editor.set_instance_managed(100, true, 3);
        editor.set_instance_managed(-1, true, 3);
        assert!(!editor.is_instance_managed(100), "Out of range instances are ignored");
        assert!(save(&mut editor, &mut config).is_empty() && config.managed_instances == Some(vec![0, 2]));
        let policy = BotPolicy::create(Some(&config)).policy.unwrap();
        assert!(policy.is_managed(0) && !policy.is_managed(1) && policy.is_managed(2), "The bot uses what was saved");
        editor.load(&config);
        assert!(!editor.is_dirty() && !editor.is_instance_managed(1), "The saved choice comes back after loading");
        editor.set_instance_managed(1, true, 3);
        editor.set_instance_managed(2, false, 3);
        assert!(save(&mut editor, &mut config).is_empty() && config.managed_instances == Some(vec![0, 1]));
    }

    #[test]
    fn the_admin_channel_is_only_widened_here() {
        let root = tempfile::tempdir().unwrap();
        let mut config = valid_config(&root.path().join("channel.json"));
        config.set_admin_channel(CHANNEL).unwrap();
        config.status_message_ids.insert(0, 900_000_000_000_000_001);
        config.save().unwrap();
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        editor.lockout_attempts = 7;
        // The bot sets another channel meanwhile.
        config.set_admin_channel(CHANNEL + 1).unwrap();
        config.status_message_ids.insert(1, 900_000_000_000_000_002);
        assert!(
            save(&mut editor, &mut config).is_empty()
                && config.allowed_channel_ids == [CHANNEL + 1]
                && config.lockout_attempts == 7
                && config.status_message_ids.len() == 1,
            "Saving keeps the admin channel and status messages the bot set meanwhile"
        );
        editor.refresh_admin_channels(&config);
        assert_eq!(editor.admin_channel_ids(), [CHANNEL + 1], "The panel shows the channel the bot set");
        editor.clear_admin_channel();
        assert!(editor.clear_admin_channel_pending() && editor.is_dirty() && config.allowed_channel_ids.len() == 1);
        assert!(
            save(&mut editor, &mut config).is_empty()
                && config.allowed_channel_ids.is_empty()
                && !editor.clear_admin_channel_pending(),
            "Saving allows all channels again"
        );

        // Another server: the status messages of the old one go, the admin channel stays (fail closed).
        let mut moved = valid_config(&root.path().join("move.json"));
        moved.set_admin_channel(CHANNEL).unwrap();
        moved.status_message_ids.insert(0, 123_456_789_012_345_678);
        moved.save().unwrap();
        let mut move_editor = DiscordBotSettingsEditor::new();
        move_editor.load(&moved);
        move_editor.set_guild_id_text("100000000000000009");
        assert!(
            save(&mut move_editor, &mut moved).is_empty()
                && moved.guild_id == 100_000_000_000_000_009
                && moved.allowed_channel_ids == [CHANNEL]
                && moved.status_message_ids.is_empty(),
            "Saving another server drops the status messages of the old one but keeps the admin channel"
        );
    }

    #[test]
    fn names_pictures_and_the_community_log() {
        let root = tempfile::tempdir().unwrap();
        let mut config = valid_config(&root.path().join("names.json"));
        let l = Lang::En;
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        editor.audit_name = "  Wächter ".into();
        editor.audit_avatar_url = "https://example.org/a.png".into();
        editor.community_enabled = true;
        editor.community_name = "Schatten und Licht Server".into();
        editor.community_avatar_url = "https://example.org/b.png".into();
        editor.community_lead_minutes = 45;
        assert!(editor.is_dirty(), "Name, picture and community log are edits");
        assert!(save(&mut editor, &mut config).is_empty());
        assert!(
            config.audit_name == "Wächter"
                && config.audit_avatar_url == "https://example.org/a.png"
                && config.community_enabled
                && config.community_name == "Schatten und Licht Server"
                && config.community_avatar_url == "https://example.org/b.png"
                && config.community_lead_minutes == 45,
            "Name, picture and community log are saved"
        );
        editor.load(&config);
        assert!(!editor.is_dirty() && editor.community_name == "Schatten und Licht Server" && editor.community_enabled);
        editor.audit_name = "Wächter  ".into();
        assert!(!editor.is_dirty(), "Spaces at the end of a name are no edit");

        editor.community_avatar_url = "http://example.org/b.png".into();
        let url_issues = editor.validate(&config).issues;
        let saved = json(&config);
        assert!(
            url_issues.len() == 1
                && url_issues[0].kind == BotConfigIssueKind::InvalidUrl
                && url_issues[0].detail == "CommunityAvatarUrl"
                && texts::issue(l, &url_issues[0]).contains(l.tr("DiscordBotCommunityAvatar"))
                && save(&mut editor, &mut config).len() == 1
                && json(&config) == saved,
            "A picture that is not an https link is refused, by the name of its field, and nothing is saved"
        );
        editor.community_avatar_url = "https://example.org/b.png".into();
        editor.community_lead_minutes = 61;
        assert!(
            editor
                .validate(&config)
                .issues
                .iter()
                .any(|x| x.kind == BotConfigIssueKind::InvalidLimit && x.detail.starts_with("CommunityLeadMinutes")),
            "The lead time is limited to an hour"
        );
        editor.community_lead_minutes = 45;
        editor.community_name =
            ["MTIzNDU2Nzg5MDEyMzQ1Njc4", "GabcDE", "abcdefghijklmnopqrstuvwxyz0123456789ABCD"].join(".");
        let name_issues = editor.validate(&config).issues;
        assert!(
            name_issues.len() == 1
                && name_issues[0].kind == BotConfigIssueKind::InvalidName
                && name_issues[0].detail == "CommunityName"
                && texts::issue(l, &name_issues[0]).contains(l.tr("DiscordBotCommunityName"))
                && !texts::issue(l, &name_issues[0]).contains("abcdefghijklmnop")
                && save(&mut editor, &mut config).len() == 1
                && json(&config) == saved,
            "A token in the name is refused without repeating it, and nothing is saved"
        );
        editor.community_name = "Discord Wächter".into();
        assert!(
            editor.validate(&config).issues.iter().any(|x| x.kind == BotConfigIssueKind::InvalidName)
                && save(&mut editor, &mut config).len() == 1
                && json(&config) == saved,
            "A name Discord refuses is told in the settings"
        );

        // The bot account takes the name and picture of the community log: its name is shorter.
        editor.load(&config);
        editor.community_name = "N".repeat(33);
        assert!(editor.is_dirty() && editor.validate(&config).is_valid(), "A long name is fine for the webhook alone");
        editor.bot_takes_community_identity = true;
        let length = editor.validate(&config).issues;
        assert!(
            length.len() == 1
                && length[0].kind == BotConfigIssueKind::BotNameLength
                && length[0].detail == "CommunityName"
                && texts::issue(l, &length[0]).contains(l.tr("DiscordBotCommunityName"))
                && save(&mut editor, &mut config).len() == 1
                && !config.bot_takes_community_identity,
            "A name too long for a bot account is refused when the bot is to take it"
        );
        editor.community_name = "Schatten und Licht Server".into();
        assert!(save(&mut editor, &mut config).is_empty() && config.bot_takes_community_identity);
        editor.load(&config);
        assert!(editor.bot_takes_community_identity && !editor.is_dirty(), "...and comes back after loading");

        // The mod update log: its own switch, name and picture.
        editor.mod_updates_enabled = true;
        editor.mod_updates_name = "  Mod Watcher ".into();
        editor.mod_updates_avatar_url = "https://example.org/w.png".into();
        assert!(editor.is_dirty() && save(&mut editor, &mut config).is_empty());
        assert!(
            config.mod_updates_enabled
                && config.mod_updates_name == "Mod Watcher"
                && config.mod_updates_avatar_url == "https://example.org/w.png"
        );
        editor.load(&config);
        assert!(!editor.is_dirty() && editor.mod_updates_enabled && editor.mod_updates_name == "Mod Watcher");
        editor.mod_updates_avatar_url = "http://example.org/w.png".into();
        let mod_issues = editor.validate(&config).issues;
        let before_mods = json(&config);
        assert!(
            mod_issues.len() == 1
                && mod_issues[0].kind == BotConfigIssueKind::InvalidUrl
                && mod_issues[0].detail == "ModUpdatesAvatarUrl"
                && texts::issue(l, &mod_issues[0]).contains(l.tr("DiscordBotModUpdatesAvatar"))
                && save(&mut editor, &mut config).len() == 1
                && json(&config) == before_mods
        );
        editor.mod_updates_avatar_url = "https://example.org/w.png".into();
        editor.mod_updates_name = "Discord Mods".into();
        assert!(
            editor
                .validate(&config)
                .issues
                .iter()
                .any(|x| x.kind == BotConfigIssueKind::InvalidName && x.detail == "ModUpdatesName")
                && save(&mut editor, &mut config).len() == 1
                && json(&config) == before_mods,
            "A name Discord refuses is refused for the mod update log too"
        );
        editor.load(&config);
        editor.bot_takes_community_identity = false;
        assert!(editor.is_dirty(), "Switching it off is an edit");
        editor.audit_avatar_url =
            "https://discord.com/api/webhooks/123456789012345678/abcdefghijklmnopqrstuvwxyz0123456789ABCD".into();
        assert!(
            editor
                .validate(&config)
                .issues
                .iter()
                .any(|x| x.kind == BotConfigIssueKind::InvalidUrl && x.detail == "AuditAvatarUrl"),
            "A webhook address is no picture link"
        );
    }

    #[test]
    fn postponement_choices_are_whole_minutes() {
        let root = tempfile::tempdir().unwrap();
        let mut config = valid_config(&root.path().join("choices.json"));
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        assert_eq!(editor.postpone_choices_text, "15, 30, 60, 120, 180, 360");
        editor.postpone_choices_text = "15, abc".into();
        let issues = editor.validate(&config).issues;
        assert!(issues.len() == 1 && issues[0].kind == BotConfigIssueKind::InvalidPostponeChoices, "Refused once");
        editor.postpone_choices_text = String::new();
        assert!(kinds(&editor.validate(&config).issues).contains(&BotConfigIssueKind::InvalidPostponeChoices));
        editor.postpone_choices_text = "30 ; 15,15".into();
        editor.max_pause_minutes = 20;
        assert!(
            kinds(&editor.validate(&config).issues).contains(&BotConfigIssueKind::InvalidPostponeChoices),
            "A choice longer than the longest postponement is refused"
        );
        editor.max_pause_minutes = 30;
        assert!(save(&mut editor, &mut config).is_empty() && config.postpone_choices == [15, 30], "Sorted, once each");
        editor.postpone_choices_text = "15,30".into();
        assert!(!editor.is_dirty(), "Spaces in the choices are no edit");
        assert_eq!(try_parse_choices("15 30\t60"), Some(vec![15, 30, 60]));
        assert!(try_parse_choices("15,-5").is_none() && try_parse_choices("999999").is_none());
        assert_eq!(try_parse_choices("  "), Some(vec![]));
    }

    #[test]
    fn the_ranges_of_the_panel_are_the_ones_the_bot_accepts() {
        type Set = fn(&mut DiscordBotConfig, i32);
        let cases: [(BotLimitRange, Set, &str); 8] = [
            (limits::COOLDOWN, |c, v| c.cooldown_seconds = v, "CooldownSeconds"),
            (limits::CRITICAL_LIMIT, |c, v| c.critical_limit = v, "CriticalLimit"),
            (limits::CRITICAL_WINDOW, |c, v| c.critical_window_minutes = v, "CriticalWindowMinutes"),
            (limits::LOCKOUT_ATTEMPTS, |c, v| c.lockout_attempts = v, "LockoutAttempts"),
            (limits::LOCKOUT_MINUTES, |c, v| c.lockout_minutes = v, "LockoutMinutes"),
            (limits::ACTION_DELAY, |c, v| c.action_delay_minutes = v, "ActionDelayMinutes"),
            (limits::COMMUNITY_LEAD, |c, v| c.community_lead_minutes = v, "CommunityLeadMinutes"),
            (
                limits::MAX_PAUSE,
                |c, v| {
                    c.max_pause_minutes = v;
                    c.postpone_choices = vec![1];
                },
                "MaxPauseMinutes",
            ),
        ];
        for (range, set, name) in cases {
            for (value, valid) in [(range.min, true), (range.max, true), (range.min - 1, false), (range.max + 1, false)]
            {
                let mut config = valid_config(Path::new(""));
                set(&mut config, value);
                assert_eq!(BotPolicy::create(Some(&config)).is_valid(), valid, "{name} = {value}");
            }
            assert!(texts::field_label(Lang::En, name).is_some_and(|x| !x.is_empty()), "{name} has a label");
        }
        assert_eq!(limits::MAX_PAUSE.max, HARD_MAX_PAUSE_MINUTES, "The longest postponement ends at the hard limit");
    }
}
