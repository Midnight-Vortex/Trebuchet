//! The settings of the bot (port of `DiscordBotConfig.cs`): one JSON file per game edition next to
//! `settings.<edition>.json`, `discord-bot.<legacy|enhanced|enhancedptc>.json`. It holds no secret. IDs are written as
//! text (JSON tools lose digits of numbers above 2^53) and read from numbers or text. A damaged file is never repaired
//! from its backup: the bot stays off ([`DiscordBotConfig::load_strict`]).

use crate::command::{BotCommand, ENABLED_BY_DEFAULT, bot_id};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use trebuchet_core::GameEdition;

/// No postponement is longer than a day (`HardMaxPauseMinutes`).
pub const HARD_MAX_PAUSE_MINUTES: i32 = 24 * 60;
/// The most critical actions per server that can be set (`MaxCriticalLimit`).
pub const MAX_CRITICAL_LIMIT: i32 = 50;
/// Critical actions per server in the window by default (`DefaultCriticalLimit`).
pub const DEFAULT_CRITICAL_LIMIT: i32 = 10;
/// How long before a planned restart the community is told by default (`DefaultCommunityLeadMinutes`).
pub const DEFAULT_COMMUNITY_LEAD_MINUTES: i32 = 30;
/// The status of a server knows a scheduled restart one hour ahead (`MaxCommunityLeadMinutes`).
pub const MAX_COMMUNITY_LEAD_MINUTES: i32 = 60;
/// A webhook name is at most 80 characters (`MaxIdentityNameLength`).
pub const MAX_IDENTITY_NAME_LENGTH: usize = 80;
/// The name of a bot account has 2 to 32 characters (`MinBotUsernameLength`).
pub const MIN_BOT_USERNAME_LENGTH: usize = 2;
/// See [`MIN_BOT_USERNAME_LENGTH`] (`MaxBotUsernameLength`).
pub const MAX_BOT_USERNAME_LENGTH: usize = 32;
/// The longest link to a picture (`MaxAvatarUrlLength`).
pub const MAX_AVATAR_URL_LENGTH: usize = 512;
/// The most postpone choices (`MaxPostponeChoices`).
pub const MAX_POSTPONE_CHOICES: usize = 25;
const OLD_DEFAULT_CRITICAL_LIMIT: i32 = 3;
const OLD_DEFAULT_CRITICAL_WINDOW_MINUTES: i32 = 10;
const LIMITS_VERSION_CURRENT: i32 = 3;

/// Why the settings could not be loaded or saved.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file is not valid JSON. It was left as it is, a backup may exist next to it.
    #[error("The file is damaged (no valid JSON). It was left as it is, a backup may exist next to it.")]
    Damaged,
    /// Well formed JSON that does not fit (a value of the wrong type).
    #[error("The settings could not be loaded: {0}")]
    Invalid(serde_json::Error),
    /// The file could not be read or written.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// A channel ID that is no Discord ID.
    #[error("Not a Discord channel ID")]
    NotAnId,
}

/// The settings of the Discord bot (port of `DiscordBotConfig`). Everything not valid or not set means the bot does not
/// start and nobody is allowed anything (see [`crate::policy::BotPolicy`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DiscordBotConfig {
    /// Start the bot together with Trebuchet. Off until someone switches it on.
    #[serde(default)]
    pub auto_start: bool,
    /// Language of the messages of the bot: "de" or "en" (null or blank: "de").
    #[serde(default = "default_language", deserialize_with = "de_language")]
    pub language: String,
    /// The only Discord server (guild) the bot works for.
    #[serde(default, with = "id")]
    pub guild_id: u64,
    /// The one user who can not be removed and the only one who may use the super admin commands.
    #[serde(default, with = "id")]
    pub super_admin_user_id: u64,
    /// More users who may use the bot (they also need one of the roles).
    #[serde(default, with = "id_list")]
    pub allowed_user_ids: Vec<u64>,
    /// Roles that may use the bot.
    #[serde(default, with = "id_list")]
    pub allowed_role_ids: Vec<u64>,
    /// Channels the bot answers in. Empty: every channel.
    #[serde(default, with = "id_list")]
    pub allowed_channel_ids: Vec<u64>,
    /// Optional channel the bot writes everything it does into. 0: none.
    #[serde(default, with = "id")]
    pub audit_channel_id: u64,
    /// The name of the audit log through its webhook. Empty: the one of the webhook.
    #[serde(default, deserialize_with = "de_text")]
    pub audit_name: String,
    /// The picture (https link) of the audit log. Empty: the one of the webhook.
    #[serde(default, deserialize_with = "de_text")]
    pub audit_avatar_url: String,
    /// The community log is on.
    #[serde(default)]
    pub community_enabled: bool,
    /// The name of the community log. Empty: the name of the webhook.
    #[serde(default, deserialize_with = "de_text")]
    pub community_name: String,
    /// The picture of the community log.
    #[serde(default, deserialize_with = "de_text")]
    pub community_avatar_url: String,
    /// How long before a planned restart or stop the community is told (minutes).
    #[serde(default = "default_lead")]
    pub community_lead_minutes: i32,
    /// The bot account itself takes the name and picture of the community log.
    #[serde(default)]
    pub bot_takes_community_identity: bool,
    /// The mod update log is on.
    #[serde(default)]
    pub mod_updates_enabled: bool,
    /// The name of the mod update log.
    #[serde(default, deserialize_with = "de_text")]
    pub mod_updates_name: String,
    /// The picture of the mod update log.
    #[serde(default, deserialize_with = "de_text")]
    pub mod_updates_avatar_url: String,
    /// Names of the commands that are switched on. A command missing here is off (null: none).
    #[serde(default = "default_enabled_commands", deserialize_with = "de_list")]
    pub enabled_commands: Vec<String>,
    /// Seconds a user has to wait between two commands.
    #[serde(default = "default_cooldown")]
    pub cooldown_seconds: i32,
    /// Critical actions allowed per server within the window.
    #[serde(default = "default_critical_limit")]
    pub critical_limit: i32,
    /// The window of the critical limit (minutes).
    #[serde(default = "default_ten")]
    pub critical_window_minutes: i32,
    /// Refused commands within the lockout time that lock a user out.
    #[serde(default = "default_lockout_attempts")]
    pub lockout_attempts: i32,
    /// Minutes of the lockout.
    #[serde(default = "default_ten")]
    pub lockout_minutes: i32,
    /// The longest postponement in minutes.
    #[serde(default = "default_max_pause")]
    pub max_pause_minutes: i32,
    /// Warning time in minutes before a restart or stop started from Discord.
    #[serde(default = "default_action_delay")]
    pub action_delay_minutes: i32,
    /// The minutes offered when something is postponed (null: none).
    #[serde(default = "default_postpone_choices", deserialize_with = "de_list")]
    pub postpone_choices: Vec<i32>,
    /// The server instances the bot shows and controls. `None`: all of them; a list: only these.
    #[serde(default)]
    pub managed_instances: Option<Vec<i32>>,
    /// Message of the status embed per server instance.
    #[serde(default, with = "id_map")]
    pub status_message_ids: BTreeMap<i32, u64>,
    /// Which defaults of the limits the file was written with.
    #[serde(default)]
    pub limits_version: i32,
    /// Where the settings are saved (not part of the file).
    #[serde(skip)]
    pub file_path: PathBuf,
}

fn default_language() -> String {
    "de".into()
}
fn default_lead() -> i32 {
    DEFAULT_COMMUNITY_LEAD_MINUTES
}
fn default_enabled_commands() -> Vec<String> {
    ENABLED_BY_DEFAULT.iter().map(|c| c.name().to_string()).collect()
}
fn default_cooldown() -> i32 {
    3
}
fn default_critical_limit() -> i32 {
    DEFAULT_CRITICAL_LIMIT
}
fn default_ten() -> i32 {
    10
}
fn default_lockout_attempts() -> i32 {
    5
}
fn default_max_pause() -> i32 {
    360
}
fn default_action_delay() -> i32 {
    5
}
fn default_postpone_choices() -> Vec<i32> {
    vec![15, 30, 60, 120, 180, 360]
}

fn de_language<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    Ok(value.filter(|v| !v.trim().is_empty()).unwrap_or_else(default_language))
}

fn de_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

fn de_list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// An ID as JSON: a number or a text with the number.
#[derive(Deserialize)]
#[serde(untagged)]
enum IdValue {
    Number(u64),
    Text(String),
}

impl IdValue {
    fn value<E: serde::de::Error>(self) -> Result<u64, E> {
        match self {
            IdValue::Number(n) => Ok(n),
            IdValue::Text(t) => t.parse::<u64>().map_err(|_| E::custom(format!("not a number: {t}"))),
        }
    }
}

mod id {
    use super::*;

    pub fn serialize<S: Serializer>(value: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        IdValue::deserialize(d)?.value()
    }
}

mod id_list {
    use super::*;

    pub fn serialize<S: Serializer>(values: &[u64], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(values.iter().map(|v| v.to_string()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
        Option::<Vec<IdValue>>::deserialize(d)?.unwrap_or_default().into_iter().map(IdValue::value).collect()
    }
}

mod id_map {
    use super::*;

    pub fn serialize<S: Serializer>(values: &BTreeMap<i32, u64>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(values.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<i32, u64>, D::Error> {
        let raw = Option::<BTreeMap<String, IdValue>>::deserialize(d)?.unwrap_or_default();
        raw.into_iter()
            .map(|(k, v)| {
                let key = k.parse::<i32>().map_err(|_| serde::de::Error::custom(format!("not an instance: {k}")))?;
                Ok((key, v.value()?))
            })
            .collect()
    }
}

impl Default for DiscordBotConfig {
    fn default() -> Self {
        Self {
            auto_start: false,
            language: default_language(),
            guild_id: 0,
            super_admin_user_id: 0,
            allowed_user_ids: Vec::new(),
            allowed_role_ids: Vec::new(),
            allowed_channel_ids: Vec::new(),
            audit_channel_id: 0,
            audit_name: String::new(),
            audit_avatar_url: String::new(),
            community_enabled: false,
            community_name: String::new(),
            community_avatar_url: String::new(),
            community_lead_minutes: DEFAULT_COMMUNITY_LEAD_MINUTES,
            bot_takes_community_identity: false,
            mod_updates_enabled: false,
            mod_updates_name: String::new(),
            mod_updates_avatar_url: String::new(),
            enabled_commands: default_enabled_commands(),
            cooldown_seconds: 3,
            critical_limit: DEFAULT_CRITICAL_LIMIT,
            critical_window_minutes: 10,
            lockout_attempts: 5,
            lockout_minutes: 10,
            max_pause_minutes: 360,
            action_delay_minutes: 5,
            postpone_choices: default_postpone_choices(),
            managed_instances: None,
            status_message_ids: BTreeMap::new(),
            limits_version: 0,
            file_path: PathBuf::new(),
        }
    }
}

impl DiscordBotConfig {
    /// The file name of an edition: `discord-bot.<legacy|enhanced|enhancedptc>.json` (`GetPath`).
    pub fn file_name(edition: GameEdition) -> String {
        let name = match edition {
            GameEdition::Legacy => "legacy",
            GameEdition::Enhanced => "enhanced",
            GameEdition::EnhancedPtc => "enhancedptc",
        };
        format!("discord-bot.{name}.json")
    }

    /// The settings file of an edition in a folder.
    pub fn path_in(folder: &Path, edition: GameEdition) -> PathBuf {
        folder.join(Self::file_name(edition))
    }

    /// The settings file in the configuration folder of Trebuchet (`%APPDATA%\totchinuko\trebuchet`), which is created
    /// when missing (`GetPath`).
    pub fn default_path(edition: GameEdition) -> Option<PathBuf> {
        let folder = trebuchet_core::paths::app_config_dir()?;
        std::fs::create_dir_all(&folder).ok()?;
        Some(Self::path_in(&folder, edition))
    }

    /// The token file next to the settings: `discord-bot.<edition>.token` (`GetTokenPath`).
    pub fn token_path(settings_path: &Path) -> PathBuf {
        settings_path.with_extension("token")
    }

    /// New settings (the defaults) that will be saved at `path` (`CreateConfig`).
    pub fn create(path: impl Into<PathBuf>) -> Self {
        Self { file_path: path.into(), ..Self::default() }
    }

    /// Where the settings are saved.
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// Sets where the settings are saved.
    pub fn set_file_path(&mut self, path: impl Into<PathBuf>) {
        self.file_path = path.into();
    }

    /// Loads the settings the way the bot needs them (`LoadStrict`): a damaged file is an error and stays as it is (it is
    /// never repaired from its backup, which may still hold users or roles removed on purpose). A missing file gives
    /// settings that allow nothing. The limits of old files are upgraded once.
    pub fn load_strict(path: &Path) -> Result<Self, ConfigError> {
        let mut config = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            if !is_well_formed_json(&text) {
                return Err(ConfigError::Damaged);
            }
            let mut config: Self = serde_json::from_str(&text).map_err(ConfigError::Invalid)?;
            config.file_path = path.to_path_buf();
            config
        } else {
            Self::create(path)
        };
        config.upgrade_limits();
        Ok(config)
    }

    /// The settings as JSON, indented like the C# writer (`WriteIndented`).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// Saves to [`file_path`](Self::file_path) crash safe: a temporary file is written and flushed, the old file is kept
    /// as `.bak`, then the new one is swapped in (`SaveFile`, `WriteAllTextAtomic`).
    pub fn save(&self) -> Result<(), ConfigError> {
        write_atomic(&self.file_path, self.to_json().as_bytes())?;
        Ok(())
    }

    /// A file of an older version still holding the old default of critical actions (3) gets the new default once, and
    /// whoever may postpone may cancel (`UpgradeLimits`).
    pub fn upgrade_limits(&mut self) {
        if self.limits_version >= LIMITS_VERSION_CURRENT {
            return;
        }
        if self.limits_version < 2
            && self.critical_limit == OLD_DEFAULT_CRITICAL_LIMIT
            && self.critical_window_minutes == OLD_DEFAULT_CRITICAL_WINDOW_MINUTES
        {
            self.critical_limit = DEFAULT_CRITICAL_LIMIT;
        }
        if self.limits_version < 3 && self.is_enabled(BotCommand::Postpone) && !self.is_enabled(BotCommand::Cancel) {
            self.set_enabled(BotCommand::Cancel, true);
        }
        self.limits_version = LIMITS_VERSION_CURRENT;
    }

    /// The command is switched on (`IsEnabled`).
    pub fn is_enabled(&self, command: BotCommand) -> bool {
        self.enabled_commands.iter().any(|c| c == command.name())
    }

    /// Switches a command on or off (`SetEnabled`).
    pub fn set_enabled(&mut self, command: BotCommand, enabled: bool) {
        self.enabled_commands.retain(|c| c != command.name());
        if enabled {
            self.enabled_commands.push(command.name().to_string());
        }
    }

    /// The bot answers in this channel only (`SetAdminChannel`). Set again for the same channel the status messages stay;
    /// for another channel they belong to the old one and are forgotten.
    pub fn set_admin_channel(&mut self, channel_id: u64) -> Result<(), ConfigError> {
        if !bot_id::is_valid(channel_id) {
            return Err(ConfigError::NotAnId);
        }
        let same_channel = self.allowed_channel_ids.first() == Some(&channel_id);
        self.allowed_channel_ids = vec![channel_id];
        if !same_channel {
            self.status_message_ids.clear();
        }
        Ok(())
    }

    /// Adds a user (`AddUser`): false for an invalid or known ID.
    pub fn add_user(&mut self, id: u64) -> bool {
        add_id(&mut self.allowed_user_ids, id)
    }

    /// Adds a role (`AddRole`).
    pub fn add_role(&mut self, id: u64) -> bool {
        add_id(&mut self.allowed_role_ids, id)
    }

    /// Removes a user (`RemoveUser`): false for the super admin, who can not be removed.
    pub fn remove_user(&mut self, id: u64) -> bool {
        if id == self.super_admin_user_id {
            return false;
        }
        let before = self.allowed_user_ids.len();
        self.allowed_user_ids.retain(|x| *x != id);
        self.allowed_user_ids.len() != before
    }

    /// Removes a role (`RemoveRole`).
    pub fn remove_role(&mut self, id: u64) -> bool {
        let before = self.allowed_role_ids.len();
        self.allowed_role_ids.retain(|x| *x != id);
        self.allowed_role_ids.len() != before
    }
}

fn add_id(list: &mut Vec<u64>, id: u64) -> bool {
    if !bot_id::is_valid(id) || list.contains(&id) {
        return false;
    }
    list.push(id);
    true
}

/// `JsonFile.IsWellFormedJson`: a JSON object.
fn is_well_formed_json(text: &str) -> bool {
    !text.trim().is_empty()
        && matches!(serde_json::from_str::<serde_json::Value>(text), Ok(serde_json::Value::Object(_)))
}

/// Writes `bytes` to a temporary file, flushes it to disk, keeps the old file as `.bak` and swaps the new one in
/// (`JsonFileStorage.WriteAllTextAtomic`). Retried twice when a virus scanner holds a file for a moment.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    let temp = suffixed(path, ".tmp");
    let result = (|| {
        {
            let mut file = std::fs::File::create(&temp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        let mut attempt = 1;
        loop {
            match swap_in(&temp, path) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 3 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn swap_in(temp: &Path, path: &Path) -> std::io::Result<()> {
    if path.exists() {
        // The previous good version; a locked backup is no reason not to save.
        let _ = std::fs::copy(path, suffixed(path, ".bak"));
    }
    std::fs::rename(temp, path)
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: u64 = 100_000_000_000_000_001;
    const SUPER_ADMIN: u64 = 200_000_000_000_000_001;
    const OPERATOR: u64 = 200_000_000_000_000_002;
    const ROLE: u64 = 300_000_000_000_000_001;
    const CHANNEL: u64 = 400_000_000_000_000_001;

    #[test]
    fn users_roles_and_channel() {
        let mut rules = DiscordBotConfig { guild_id: GUILD, super_admin_user_id: SUPER_ADMIN, ..Default::default() };
        rules.add_user(OPERATOR);
        rules.add_user(SUPER_ADMIN);
        assert!(!rules.remove_user(SUPER_ADMIN) && rules.allowed_user_ids.contains(&SUPER_ADMIN));
        assert!(rules.remove_user(OPERATOR) && !rules.remove_user(OPERATOR));
        assert!(!rules.add_user(5) && rules.add_user(OPERATOR) && !rules.add_user(OPERATOR));
        rules.status_message_ids.insert(0, 123_456_789_012_345_678);
        rules.set_admin_channel(CHANNEL).unwrap();
        assert!(rules.allowed_channel_ids == [CHANNEL] && rules.status_message_ids.is_empty());
        rules.status_message_ids.insert(0, 123_456_789_012_345_678);
        rules.set_admin_channel(CHANNEL).unwrap();
        assert_eq!(rules.status_message_ids.len(), 1, "Setting the same channel keeps its status messages");
        assert!(rules.set_admin_channel(12).is_err());
    }

    #[test]
    fn ids_are_written_as_text_and_read_from_numbers() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("discord-bot.test.json");
        let mut saved = DiscordBotConfig::create(&path);
        saved.guild_id = GUILD;
        saved.super_admin_user_id = SUPER_ADMIN;
        saved.add_user(OPERATOR);
        saved.add_role(ROLE);
        saved.status_message_ids.insert(1, 123_456_789_012_345_678);
        saved.save().unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains(&format!("\"{GUILD}\"")) && json.contains("\"123456789012345678\""));
        assert!(json.contains("\n  \"AutoStart\": false,"), "indented like the C# writer: {json}");
        let loaded = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(
            loaded.guild_id == GUILD
                && loaded.allowed_user_ids == [OPERATOR]
                && loaded.status_message_ids[&1] == 123_456_789_012_345_678
        );
        assert!(!loaded.auto_start && loaded.is_enabled(BotCommand::Postpone));
        saved.save().unwrap();
        assert!(suffixed(&path, ".bak").exists(), "The old file stays as .bak");

        std::fs::write(
            &path,
            format!(r#"{{"GuildId": {GUILD}, "SuperAdminUserId": {SUPER_ADMIN}, "AllowedRoleIds": [{ROLE}]}}"#),
        )
        .unwrap();
        let numbers = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(numbers.guild_id == GUILD && numbers.allowed_role_ids == [ROLE]);

        std::fs::write(
            &path,
            format!(
                r#"{{ "GuildId": "{GUILD}", "AllowedUserIds": null, "AllowedRoleIds": null, "AllowedChannelIds": null, "EnabledCommands": null, "PostponeChoices": null, "StatusMessageIds": null, "Language": null }}"#
            ),
        )
        .unwrap();
        let nulls = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(nulls.allowed_user_ids.is_empty() && nulls.status_message_ids.is_empty() && nulls.language == "de");
        assert!(!nulls.is_enabled(BotCommand::Status) && nulls.postpone_choices.is_empty());

        std::fs::write(&path, "{ this is not json").unwrap();
        assert!(matches!(DiscordBotConfig::load_strict(&path), Err(ConfigError::Damaged)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ this is not json", "A damaged file stays as it is");
        std::fs::write(&path, r#"{ "CooldownSeconds": "three" }"#).unwrap();
        assert!(matches!(DiscordBotConfig::load_strict(&path), Err(ConfigError::Invalid(_))));
        let missing = DiscordBotConfig::load_strict(&folder.path().join("none.json")).unwrap();
        assert_eq!(missing.guild_id, 0);
    }

    #[test]
    fn managed_servers_survive_and_old_names_are_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("servers.json");
        let mut config = DiscordBotConfig::create(&path);
        config.managed_instances = Some(vec![1, 3]);
        config.save().unwrap();
        assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().managed_instances, Some(vec![1, 3]));
        std::fs::write(&path, r#"{ "ManagedInstances": null, "InstanceNames": { "0": "Haupt" } }"#).unwrap();
        assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().managed_instances, None);
    }

    #[test]
    fn limits_of_old_files_are_upgraded_once() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("limits.json");
        assert_eq!(DiscordBotConfig::default().critical_limit, 10);
        std::fs::write(&path, r#"{ "CriticalLimit": 3, "CriticalWindowMinutes": 10 }"#).unwrap();
        let mut upgraded = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(upgraded.critical_limit == 10 && upgraded.limits_version == 3);
        upgraded.critical_limit = 3;
        upgraded.save().unwrap();
        let chosen = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(chosen.critical_limit == 3 && chosen.limits_version == 3, "Three chosen afterwards stays three");
        std::fs::write(&path, r#"{ "CriticalLimit": 3, "CriticalWindowMinutes": 5 }"#).unwrap();
        assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().critical_limit, 3);
        std::fs::write(&path, r#"{ "CriticalLimit": 5 }"#).unwrap();
        assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().critical_limit, 5);
        std::fs::write(&path, "{ }").unwrap();
        assert_eq!(DiscordBotConfig::load_strict(&path).unwrap().critical_limit, 10);

        std::fs::write(&path, r#"{ "EnabledCommands": ["Status", "Postpone"] }"#).unwrap();
        let mut with_cancel = DiscordBotConfig::load_strict(&path).unwrap();
        assert!(with_cancel.is_enabled(BotCommand::Cancel) && with_cancel.is_enabled(BotCommand::Postpone));
        assert!(!with_cancel.is_enabled(BotCommand::Stop));
        with_cancel.set_enabled(BotCommand::Cancel, false);
        with_cancel.save().unwrap();
        assert!(
            !DiscordBotConfig::load_strict(&path).unwrap().is_enabled(BotCommand::Cancel),
            "Switched off it stays off"
        );
        std::fs::write(&path, r#"{ "EnabledCommands": ["Status"] }"#).unwrap();
        assert!(!DiscordBotConfig::load_strict(&path).unwrap().is_enabled(BotCommand::Cancel));
    }

    #[test]
    fn paths_of_the_editions() {
        assert_eq!(DiscordBotConfig::file_name(GameEdition::Legacy), "discord-bot.legacy.json");
        assert_eq!(DiscordBotConfig::file_name(GameEdition::EnhancedPtc), "discord-bot.enhancedptc.json");
        let path = DiscordBotConfig::path_in(Path::new("cfg"), GameEdition::Enhanced);
        assert_eq!(DiscordBotConfig::token_path(&path), Path::new("cfg").join("discord-bot.enhanced.token"));
    }
}
