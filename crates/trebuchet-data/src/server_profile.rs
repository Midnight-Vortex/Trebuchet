//! Server save, `ServerProfiles/<name>/profile.json` (port of `TrebuchetLib/ServerProfile.cs` and
//! `RestartWarning.cs`). The folder of the file is the `Saved` folder of the server.

use crate::dotnet::TimeSpan;
use crate::json::{null_as_default, null_items_as_default};
use crate::sequence::Sequence;
use serde::{Deserialize, Serialize};
use trebuchet_core::constants::{
    GAME_ARGS_LOG, GAME_ARGS_MOD_LIST, GAME_ARGS_USE_ALL_CORES, SERVER_ARGS_MAX_PLAYERS, SERVER_ARGS_MULTI_HOME,
    SERVER_ARGS_MULTI_HOME_HTTP,
};

/// Port of `RestartWarning`: a message sent to the players this long before a restart (DSL "Warning Messages").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RestartWarning {
    /// `Before`, default 5 minutes.
    #[serde(rename = "Before")]
    pub before: TimeSpan,
    /// `Message`.
    #[serde(rename = "Message", deserialize_with = "null_as_default")]
    pub message: String,
}

impl RestartWarning {
    /// `new RestartWarning(before, message)`.
    pub fn new(before: TimeSpan, message: impl Into<String>) -> Self {
        RestartWarning { before, message: message.into() }
    }
}

impl Default for RestartWarning {
    fn default() -> Self {
        RestartWarning { before: TimeSpan::from_minutes(5), message: String::new() }
    }
}

/// Default log filters of a server save (`ServerProfile.LogFiltersDefault`, 40 entries with the required
/// `LogOnlineSubsystemFls=Fatal`).
pub const SERVER_LOG_FILTERS_DEFAULT: [&str; 40] = [
    "LogSkinnedMeshComp=NoLogging",
    "NPC=Error",
    "LogLevelActorContainer=NoLogging",
    "LogSkeletalMesh=NoLogging",
    "LogServerStats=NoLogging",
    "LogDataTable=Error",
    "Gamecode_Building=Error",
    "Gamecode_Items=Error",
    "Gamecode_AI=Error",
    "Gamecode_Combat=Error",
    "Gamecode_NPC=Error",
    "Gamecode_Effects=Error",
    "Network=Error",
    "SmokeTest=NoLogging",
    "LogCook=Error",
    "LogSavePackage=Error",
    "LogPackageDependencyInfo=Error",
    "LogTexture=Error",
    "LogStreaming=Error",
    "LogGameMode=Error",
    "HeatmapMetrics=Error",
    "LogUObjectGlobals=Error",
    "AI=Error",
    "ItemInventory=Fatal",
    "LogScript=Error",
    "LogNetPackageMap=Error",
    "LogCharacterMovement=Error",
    "LogAnimMontage=Error",
    "Combat=Error",
    "LogStreaming=Fatal",
    "LogModController=Error",
    "LogPhysics=Error",
    "Persistence=Error",
    "LogAnimation=Error",
    "SpawnTable=Fatal",
    "LogPrimitiveComponent=Error",
    "building=Fatal",
    "ConanSandbox=NoLogging",
    "LogScriptCore=Error",
    // Without Unreal's voice interface the server asks for it twice per frame and logs an error each time.
    "LogOnlineSubsystemFls=Fatal",
];

/// Port of `ServerProfile`. Field order is the property order of the C# class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerProfile {
    /// `AdminPassword`.
    #[serde(rename = "AdminPassword", deserialize_with = "null_as_default")]
    pub admin_password: String,
    /// `CPUThreadAffinity`, default `0xffffffffffff`.
    #[serde(rename = "CPUThreadAffinity")]
    pub cpu_thread_affinity: i64,
    /// `DisableHighPrecisionMoveTool`.
    #[serde(rename = "DisableHighPrecisionMoveTool")]
    pub disable_high_precision_move_tool: bool,
    /// `EnableBattleEye`.
    #[serde(rename = "EnableBattleEye")]
    pub enable_battle_eye: bool,
    /// `EnableMultiHome`.
    #[serde(rename = "EnableMultiHome")]
    pub enable_multi_home: bool,
    /// `EnableRCon`.
    #[serde(rename = "EnableRCon")]
    pub enable_rcon: bool,
    /// `EnableVAC`.
    #[serde(rename = "EnableVAC")]
    pub enable_vac: bool,
    /// `GameClientPort`, default 7777 (raw UDP is the port + 1).
    #[serde(rename = "GameClientPort")]
    pub game_client_port: i32,
    /// `KillZombies`.
    #[serde(rename = "KillZombies")]
    pub kill_zombies: bool,
    /// `Log`.
    #[serde(rename = "Log")]
    pub log: bool,
    /// `LogFilters` ([`SERVER_LOG_FILTERS_DEFAULT`]).
    #[serde(rename = "LogFilters", deserialize_with = "null_items_as_default")]
    pub log_filters: Vec<String>,
    /// `Map`, default "/Game/Maps/ConanSandbox/ConanSandbox".
    #[serde(rename = "Map", deserialize_with = "null_as_default")]
    pub map: String,
    /// `MaximumTickRate`, default 30.
    #[serde(rename = "MaximumTickRate")]
    pub maximum_tick_rate: i32,
    /// `MaxPlayers`, default 30.
    #[serde(rename = "MaxPlayers")]
    pub max_players: i32,
    /// `MultiHomeAddress`.
    #[serde(rename = "MultiHomeAddress", deserialize_with = "null_as_default")]
    pub multi_home_address: String,
    /// `NoAISpawn`.
    #[serde(rename = "NoAISpawn")]
    pub no_ai_spawn: bool,
    /// `ProcessPriority`: 0 Normal, 1 AboveNormal, 2 High, 3 RealTime, 4 unchanged.
    #[serde(rename = "ProcessPriority")]
    pub process_priority: i32,
    /// `RConMaxKarma`, default 60.
    #[serde(rename = "RConMaxKarma")]
    pub rcon_max_karma: i32,
    /// `RConPassword`.
    #[serde(rename = "RConPassword", deserialize_with = "null_as_default")]
    pub rcon_password: String,
    /// `RConPort`, default 25575.
    #[serde(rename = "RConPort")]
    pub rcon_port: i32,
    /// `RestartWhenDown`.
    #[serde(rename = "RestartWhenDown")]
    pub restart_when_down: bool,
    /// `ServerName`, default "Conan Exiles Dedicated Server".
    #[serde(rename = "ServerName", deserialize_with = "null_as_default")]
    pub server_name: String,
    /// `ServerPassword`.
    #[serde(rename = "ServerPassword", deserialize_with = "null_as_default")]
    pub server_password: String,
    /// `ServerRegion`: 0 Europe, 1 North America, 2 Asia, 3 Australia, 4 South America, 5 Japan.
    #[serde(rename = "ServerRegion")]
    pub server_region: i32,
    /// `SourceQueryPort`, default 27015.
    #[serde(rename = "SourceQueryPort")]
    pub source_query_port: i32,
    /// `SudoSuperAdmins` (Steam IDs).
    #[serde(rename = "SudoSuperAdmins", deserialize_with = "null_items_as_default")]
    pub sudo_super_admins: Vec<String>,
    /// `UseAllCores`, default true.
    #[serde(rename = "UseAllCores")]
    pub use_all_cores: bool,
    /// `ZombieCheckSeconds`, default 300 (at least 30 in the panel).
    #[serde(rename = "ZombieCheckSeconds")]
    pub zombie_check_seconds: i32,
    /// `AutoRestart`.
    #[serde(rename = "AutoRestart")]
    pub auto_restart: bool,
    /// `AutoRestartMinUptime`, default 2 hours (at least 10 minutes in the panel).
    #[serde(rename = "AutoRestartMinUptime")]
    pub auto_restart_min_uptime: TimeSpan,
    /// `AutoRestartDailyTime`: times of day, default 12:00.
    #[serde(rename = "AutoRestartDailyTime", deserialize_with = "null_items_as_default")]
    pub auto_restart_daily_time: Vec<TimeSpan>,
    /// `AutoRestartMaxPerDay`: 0 is unlimited.
    #[serde(rename = "AutoRestartMaxPerDay")]
    pub auto_restart_max_per_day: i32,
    /// `DiscordWebHookNotifications`: several URLs split by line, comma, semicolon or space.
    #[serde(rename = "DiscordWebHookNotifications", deserialize_with = "null_as_default")]
    pub discord_web_hook_notifications: String,
    /// `DiscordBotName` (macros allowed).
    #[serde(rename = "DiscordBotName", deserialize_with = "null_as_default")]
    pub discord_bot_name: String,
    /// `DiscordTimestamp`: send as an embed with a time stamp.
    #[serde(rename = "DiscordTimestamp")]
    pub discord_timestamp: bool,
    /// `NotifyExternalIpChange`.
    #[serde(rename = "NotifyExternalIpChange")]
    pub notify_external_ip_change: bool,
    /// `AdditionalArguments`.
    #[serde(rename = "AdditionalArguments", deserialize_with = "null_as_default")]
    pub additional_arguments: String,
    /// `EnableMultiHomeHttp`, default true.
    #[serde(rename = "EnableMultiHomeHttp")]
    pub enable_multi_home_http: bool,
    /// `EnforceProcessSettings`.
    #[serde(rename = "EnforceProcessSettings")]
    pub enforce_process_settings: bool,
    /// `RequiresRestartFileCheck`, default true.
    #[serde(rename = "RequiresRestartFileCheck")]
    pub requires_restart_file_check: bool,
    /// `RConBroadcastMethod`: 0 broadcast, 1 server, 2 totpop.
    #[serde(rename = "RConBroadcastMethod")]
    pub rcon_broadcast_method: i32,
    /// `UseRestartWarnings`.
    #[serde(rename = "UseRestartWarnings")]
    pub use_restart_warnings: bool,
    /// `RestartWarnings`, default 5, 3 and 1 minute.
    #[serde(rename = "RestartWarnings", deserialize_with = "null_items_as_default")]
    pub restart_warnings: Vec<RestartWarning>,
    /// `RestartEarlyWhenEmpty`, default true.
    #[serde(rename = "RestartEarlyWhenEmpty")]
    pub restart_early_when_empty: bool,
    /// `MessageReady`.
    #[serde(rename = "MessageReady", deserialize_with = "null_as_default")]
    pub message_ready: String,
    /// `MessageRestarted`, default "Restarting the server... Reason: {reason}".
    #[serde(rename = "MessageRestarted", deserialize_with = "null_as_default")]
    pub message_restarted: String,
    /// `MessageShutdown`.
    #[serde(rename = "MessageShutdown", deserialize_with = "null_as_default")]
    pub message_shutdown: String,
    /// `BackupOnShutdown`.
    #[serde(rename = "BackupOnShutdown")]
    pub backup_on_shutdown: bool,
    /// `BackupDirectory`.
    #[serde(rename = "BackupDirectory", deserialize_with = "null_as_default")]
    pub backup_directory: String,
    /// `BackupLimitEnabled`.
    #[serde(rename = "BackupLimitEnabled")]
    pub backup_limit_enabled: bool,
    /// `BackupLimitDays`, default 7 (1 to 3650 in the panel).
    #[serde(rename = "BackupLimitDays")]
    pub backup_limit_days: i32,
    /// `ScriptMode`: see [`ServerProfile::SCRIPT_MODE_NONE`] and the following constants.
    #[serde(rename = "ScriptMode")]
    pub script_mode: i32,
    /// `ScriptPath`.
    #[serde(rename = "ScriptPath", deserialize_with = "null_as_default")]
    pub script_path: String,
    /// `ScriptArguments`.
    #[serde(rename = "ScriptArguments", deserialize_with = "null_as_default")]
    pub script_arguments: String,
    /// `VoiceChatMode`: 0 unchanged, 1 off, 2 on.
    #[serde(rename = "VoiceChatMode")]
    pub voice_chat_mode: i32,
    /// `ThrallMaxRelevantDistance`: `dw.ThrallMaxRelevantDistance` in game units; 0 writes nothing.
    #[serde(rename = "ThrallMaxRelevantDistance")]
    pub thrall_max_relevant_distance: i32,
    /// `MountModsInPlace`: Enhanced only, `dw.MountModsInPlace=1` in the Engine.ini of the server.
    #[serde(rename = "MountModsInPlace")]
    pub mount_mods_in_place: bool,
    /// `StoppingSequence`.
    #[serde(rename = "StoppingSequence", deserialize_with = "null_as_default")]
    pub stopping_sequence: Sequence,
    /// `StartingSequence`.
    #[serde(rename = "StartingSequence", deserialize_with = "null_as_default")]
    pub starting_sequence: Sequence,
}

impl ServerProfile {
    /// `CPUThreadAffinityDefault`.
    pub const CPU_THREAD_AFFINITY_DEFAULT: i64 = 0xffff_ffff_ffff;
    /// `GameClientPortDefault`.
    pub const GAME_CLIENT_PORT_DEFAULT: i32 = 7777;
    /// `MapDefault`.
    pub const MAP_DEFAULT: &'static str = "/Game/Maps/ConanSandbox/ConanSandbox";
    /// `MaximumTickRateDefault`.
    pub const MAXIMUM_TICK_RATE_DEFAULT: i32 = 30;
    /// `MaxPlayersDefault`.
    pub const MAX_PLAYERS_DEFAULT: i32 = 30;
    /// `RConMaxKarmaDefault`.
    pub const RCON_MAX_KARMA_DEFAULT: i32 = 60;
    /// `RConPortDefault`.
    pub const RCON_PORT_DEFAULT: i32 = 25575;
    /// `ServerNameDefault`.
    pub const SERVER_NAME_DEFAULT: &'static str = "Conan Exiles Dedicated Server";
    /// `SourceQueryPortDefault`.
    pub const SOURCE_QUERY_PORT_DEFAULT: i32 = 27015;
    /// `ZombieCheckSecondsDefault`.
    pub const ZOMBIE_CHECK_SECONDS_DEFAULT: i32 = 300;
    /// `AutoRestartMinUptimeDefault`.
    pub const AUTO_RESTART_MIN_UPTIME_DEFAULT: TimeSpan = TimeSpan::from_hours(2);
    /// `BackupLimitDaysDefault`.
    pub const BACKUP_LIMIT_DAYS_DEFAULT: i32 = 7;
    /// `MessageRestartedDefault`.
    pub const MESSAGE_RESTARTED_DEFAULT: &'static str = "Restarting the server... Reason: {reason}";
    /// `ThrallMaxRelevantDistanceMaximum`.
    pub const THRALL_MAX_RELEVANT_DISTANCE_MAXIMUM: i32 = 100_000;
    /// `VoiceChatUnchanged`.
    pub const VOICE_CHAT_UNCHANGED: i32 = 0;
    /// `VoiceChatDisabled`.
    pub const VOICE_CHAT_DISABLED: i32 = 1;
    /// `VoiceChatEnabled`.
    pub const VOICE_CHAT_ENABLED: i32 = 2;
    /// `ScriptModeNone`.
    pub const SCRIPT_MODE_NONE: i32 = 0;
    /// `ScriptModeBeforeStart`.
    pub const SCRIPT_MODE_BEFORE_START: i32 = 1;
    /// `ScriptModeShutdownBeforeBackup`.
    pub const SCRIPT_MODE_SHUTDOWN_BEFORE_BACKUP: i32 = 2;
    /// `ScriptModeShutdownAfterBackup`.
    pub const SCRIPT_MODE_SHUTDOWN_AFTER_BACKUP: i32 = 3;
    /// `ProcessPriorityUnchanged`: leaves priority and affinity untouched.
    pub const PROCESS_PRIORITY_UNCHANGED: i32 = 4;
    /// English texts of `RestartWarningsDefault` (5, 3 and 1 minute).
    pub const RESTART_WARNING_MESSAGES_DEFAULT: [&'static str; 3] = [
        "The server will restart in 5 minutes... Reason: {reason}",
        "3 minutes before server restart! Reason: {reason}",
        "ONE MINUTE BEFORE RESTART, GET SAFE! Reason: {reason}",
    ];

    /// `AutoRestartDailyTimeDefault`: 12:00.
    pub fn auto_restart_daily_time_default() -> Vec<TimeSpan> {
        vec![TimeSpan::from_hours(12)]
    }

    /// `RestartWarningsDefault`: 5, 3 and 1 minute with the English texts.
    pub fn restart_warnings_default() -> Vec<RestartWarning> {
        [5, 3, 1]
            .into_iter()
            .zip(Self::RESTART_WARNING_MESSAGES_DEFAULT)
            .map(|(minutes, message)| RestartWarning::new(TimeSpan::from_minutes(minutes), message))
            .collect()
    }

    /// `LogFiltersDefault` as a list.
    pub fn log_filters_default() -> Vec<String> {
        SERVER_LOG_FILTERS_DEFAULT.iter().map(|s| s.to_string()).collect()
    }

    /// Port of `GetRConBroadcastCommand`: the RCon command for messages to players.
    pub fn rcon_broadcast_command(&self) -> &'static str {
        match self.rcon_broadcast_method {
            1 => "server",
            // Popup of the Tot ! Chat mods, an RCon command of its own ("totpop <text>", no slash).
            2 => "totpop",
            _ => "broadcast",
        }
    }

    /// Port of `GetDiscordWebHooks`: the webhook URLs, split at line breaks, commas, semicolons and spaces, trimmed,
    /// without empty entries and repeats (compared without case).
    pub fn discord_web_hooks(&self) -> Vec<String> {
        let mut hooks: Vec<String> = Vec::new();
        for entry in self.discord_web_hook_notifications.split(['\n', '\r', ',', ';', ' ']) {
            let entry = entry.trim();
            if !entry.is_empty() && !hooks.iter().any(|h| crate::text::eq_ignore_case(h, entry)) {
                hooks.push(entry.to_string());
            }
        }
        hooks
    }

    /// Port of `GetServerArgs`: the command line of the server. User arguments go right after the map, like in the
    /// Dedicated Server Launcher.
    pub fn server_args(&self, modlist_path: &str) -> String {
        let mut args = vec![self.map.clone()];
        if !self.additional_arguments.trim().is_empty() {
            args.push(self.additional_arguments.trim().to_string());
        }
        if self.log {
            args.push(GAME_ARGS_LOG.into());
        }
        if self.use_all_cores {
            args.push(GAME_ARGS_USE_ALL_CORES.into());
        }
        args.push(SERVER_ARGS_MAX_PLAYERS.replace("{0}", &self.max_players.to_string()));
        args.push(GAME_ARGS_MOD_LIST.replace("{0}", modlist_path));
        if self.enable_multi_home && !self.multi_home_address.trim().is_empty() {
            let address = self.multi_home_address.trim();
            args.push(SERVER_ARGS_MULTI_HOME.replace("{0}", address));
            if self.enable_multi_home_http {
                args.push(SERVER_ARGS_MULTI_HOME_HTTP.replace("{0}", address));
            }
        }
        args.join(" ")
    }
}

impl Default for ServerProfile {
    fn default() -> Self {
        ServerProfile {
            admin_password: String::new(),
            cpu_thread_affinity: Self::CPU_THREAD_AFFINITY_DEFAULT,
            disable_high_precision_move_tool: false,
            enable_battle_eye: false,
            enable_multi_home: false,
            enable_rcon: false,
            enable_vac: false,
            game_client_port: Self::GAME_CLIENT_PORT_DEFAULT,
            kill_zombies: false,
            log: false,
            log_filters: Self::log_filters_default(),
            map: Self::MAP_DEFAULT.into(),
            maximum_tick_rate: Self::MAXIMUM_TICK_RATE_DEFAULT,
            max_players: Self::MAX_PLAYERS_DEFAULT,
            multi_home_address: String::new(),
            no_ai_spawn: false,
            process_priority: 0,
            rcon_max_karma: Self::RCON_MAX_KARMA_DEFAULT,
            rcon_password: String::new(),
            rcon_port: Self::RCON_PORT_DEFAULT,
            restart_when_down: false,
            server_name: Self::SERVER_NAME_DEFAULT.into(),
            server_password: String::new(),
            server_region: 0,
            source_query_port: Self::SOURCE_QUERY_PORT_DEFAULT,
            sudo_super_admins: Vec::new(),
            use_all_cores: true,
            zombie_check_seconds: Self::ZOMBIE_CHECK_SECONDS_DEFAULT,
            auto_restart: false,
            auto_restart_min_uptime: Self::AUTO_RESTART_MIN_UPTIME_DEFAULT,
            auto_restart_daily_time: Self::auto_restart_daily_time_default(),
            auto_restart_max_per_day: 0,
            discord_web_hook_notifications: String::new(),
            discord_bot_name: String::new(),
            discord_timestamp: false,
            notify_external_ip_change: false,
            additional_arguments: String::new(),
            enable_multi_home_http: true,
            enforce_process_settings: false,
            requires_restart_file_check: true,
            rcon_broadcast_method: 0,
            use_restart_warnings: false,
            restart_warnings: Self::restart_warnings_default(),
            restart_early_when_empty: true,
            message_ready: String::new(),
            message_restarted: Self::MESSAGE_RESTARTED_DEFAULT.into(),
            message_shutdown: String::new(),
            backup_on_shutdown: false,
            backup_directory: String::new(),
            backup_limit_enabled: false,
            backup_limit_days: Self::BACKUP_LIMIT_DAYS_DEFAULT,
            script_mode: Self::SCRIPT_MODE_NONE,
            script_path: String::new(),
            script_arguments: String::new(),
            voice_chat_mode: Self::VOICE_CHAT_UNCHANGED,
            thrall_max_relevant_distance: 0,
            mount_mods_in_place: false,
            stopping_sequence: Sequence::default(),
            starting_sequence: Sequence::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_indented};
    use crate::sequence::{MainAction, SequenceAction, WaitAction};

    #[test]
    fn defaults() {
        let profile = ServerProfile::default();
        assert_eq!(profile.log_filters.len(), 40);
        assert!(profile.log_filters.iter().any(|f| f == "LogOnlineSubsystemFls=Fatal"));
        assert_eq!(profile.restart_warnings.len(), 3);
        assert_eq!(profile.restart_warnings[2].before, TimeSpan::from_minutes(1));
        let json = to_string_indented(&profile).unwrap();
        assert!(json.contains("\"AutoRestartMinUptime\": \"02:00:00\""));
        assert!(json.contains(
            "\"AutoRestartDailyTime\": [\n    \"12:00:00\"\n  ]".replace('\n', crate::json::NEW_LINE).as_str()
        ));
        assert!(json.contains(
            "\"StartingSequence\": {\n    \"Actions\": []\n  }".replace('\n', crate::json::NEW_LINE).as_str()
        ));
        assert_eq!(from_json_str::<ServerProfile>(&json).unwrap(), profile);
        assert_eq!(from_json_str::<ServerProfile>("{}").unwrap(), profile);
    }

    #[test]
    fn sequences_round_trip() {
        let mut profile = ServerProfile::default();
        profile.stopping_sequence.actions =
            vec![SequenceAction::Wait(WaitAction::default()), SequenceAction::MainAction(MainAction {})];
        let json = to_string_indented(&profile).unwrap();
        assert!(json.contains("\"ActionType\": \"Wait\""));
        assert_eq!(from_json_str::<ServerProfile>(&json).unwrap(), profile);
    }

    #[test]
    fn webhooks_and_broadcast() {
        let profile = ServerProfile {
            discord_web_hook_notifications: "https://a/1\r\nhttps://b/2, HTTPS://A/1;https://c/3  ".into(),
            rcon_broadcast_method: 2,
            ..Default::default()
        };
        assert_eq!(profile.discord_web_hooks(), ["https://a/1", "https://b/2", "https://c/3"]);
        assert_eq!(profile.rcon_broadcast_command(), "totpop");
        assert_eq!(
            ServerProfile { rcon_broadcast_method: 7, ..Default::default() }.rcon_broadcast_command(),
            "broadcast"
        );
    }

    #[test]
    fn server_args() {
        let profile = ServerProfile {
            additional_arguments: " -nosound ".into(),
            log: true,
            enable_multi_home: true,
            multi_home_address: " 10.0.0.2 ".into(),
            ..Default::default()
        };
        assert_eq!(
            profile.server_args("C:\\m.txt"),
            "/Game/Maps/ConanSandbox/ConanSandbox -nosound -log -useallavailablecores -MaxPlayers=30 -modlist=\"C:\\m.txt\" -MULTIHOME=10.0.0.2 -MULTIHOMEHTTP=10.0.0.2"
        );
    }
}
