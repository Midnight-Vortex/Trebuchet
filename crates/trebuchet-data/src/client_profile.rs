//! Client save, `ClientProfiles/<name>/profile.json` (port of `TrebuchetLib/ClientProfile.cs` and
//! `ClientConnection.cs`).

use crate::json::{null_as_default, null_items_as_default};
use serde::{Deserialize, Serialize};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    GAME_ARGS_CONTINUE_SESSION, GAME_ARGS_EXT, GAME_ARGS_LOG, GAME_ARGS_MOD_LIST, GAME_ARGS_USE_ALL_CORES,
};

/// Port of `ClientConnection`: a server the client can join directly.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientConnection {
    /// `Name`.
    #[serde(rename = "Name", deserialize_with = "null_as_default")]
    pub name: String,
    /// `IpAddress`.
    #[serde(rename = "IpAddress", deserialize_with = "null_as_default")]
    pub ip_address: String,
    /// `Port` (0 to 65535 in the panel).
    #[serde(rename = "Port")]
    pub port: i32,
    /// `Password`.
    #[serde(rename = "Password", deserialize_with = "null_as_default")]
    pub password: String,
}

/// Default log filters of a client save (`ClientProfile.LogFiltersDefault`, 39 entries).
pub const CLIENT_LOG_FILTERS_DEFAULT: [&str; 39] = [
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
];

/// Port of `ClientProfile`. The folder of the file is the game `Saved` folder of this save.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientProfile {
    /// `AddedTexturePool` (slider 0 to 4000, step 100).
    #[serde(rename = "AddedTexturePool")]
    pub added_texture_pool: i32,
    /// `BackgroundSound`.
    #[serde(rename = "BackgroundSound")]
    pub background_sound: bool,
    /// `EnableConsoleOnHotkey`.
    #[serde(rename = "EnableConsoleOnHotkey")]
    pub enable_console_on_hotkey: bool,
    /// `ConsoleHotkey`, default "Insert".
    #[serde(rename = "ConsoleHotkey", deserialize_with = "null_as_default")]
    pub console_hotkey: String,
    /// `ConfiguredInternetSpeed`, default 50000 (slider 10000 to 100000, step 1000).
    #[serde(rename = "ConfiguredInternetSpeed")]
    pub configured_internet_speed: i32,
    /// `CPUThreadAffinity`, default `0xffffffffffff`.
    #[serde(rename = "CPUThreadAffinity")]
    pub cpu_thread_affinity: i64,
    /// `EnableAsyncScene`.
    #[serde(rename = "EnableAsyncScene")]
    pub enable_async_scene: bool,
    /// `Log`.
    #[serde(rename = "Log")]
    pub log: bool,
    /// `LogFilters` ([`CLIENT_LOG_FILTERS_DEFAULT`]).
    #[serde(rename = "LogFilters", deserialize_with = "null_items_as_default")]
    pub log_filters: Vec<String>,
    /// `MountModsInPlace`: Enhanced only, `dw.MountModsInPlace=1` in the user Engine.ini.
    #[serde(rename = "MountModsInPlace")]
    pub mount_mods_in_place: bool,
    /// `ProcessPriority`.
    #[serde(rename = "ProcessPriority")]
    pub process_priority: i32,
    /// `RemoveIntroVideo`.
    #[serde(rename = "RemoveIntroVideo")]
    pub remove_intro_video: bool,
    /// `TotAdminDoNotLoadServerList`.
    #[serde(rename = "TotAdminDoNotLoadServerList")]
    pub tot_admin_do_not_load_server_list: bool,
    /// `UltraAnisotropy`.
    #[serde(rename = "UltraAnisotropy")]
    pub ultra_anisotropy: bool,
    /// `UseAllCores`.
    #[serde(rename = "UseAllCores")]
    pub use_all_cores: bool,
    /// `ClientConnections`.
    #[serde(rename = "ClientConnections", deserialize_with = "null_items_as_default")]
    pub client_connections: Vec<ClientConnection>,
}

impl ClientProfile {
    /// `CPUThreadAffinityDefault`.
    pub const CPU_THREAD_AFFINITY_DEFAULT: i64 = 0xffff_ffff_ffff;
    /// `ConfiguredInternetSpeedDefault`.
    pub const CONFIGURED_INTERNET_SPEED_DEFAULT: i32 = 50000;
    /// `ConsoleHotkeyDefault`.
    pub const CONSOLE_HOTKEY_DEFAULT: &'static str = "Insert";
    /// `AddedTexturePoolDefault`.
    pub const ADDED_TEXTURE_POOL_DEFAULT: i32 = 0;
    /// `ProcessPriorityDefault`.
    pub const PROCESS_PRIORITY_DEFAULT: i32 = 0;

    /// Port of `GetClientArgs`: the command line of the game client for this save.
    pub fn client_args(&self, modlist_path: &str, auto_connect: bool, edition: GameEdition) -> String {
        let mut args: Vec<String> = Vec::new();
        if edition == GameEdition::EnhancedPtc {
            args.push(GAME_ARGS_EXT.into());
        }
        if self.log {
            args.push(GAME_ARGS_LOG.into());
        }
        if self.use_all_cores {
            args.push(GAME_ARGS_USE_ALL_CORES.into());
        }
        args.push(GAME_ARGS_MOD_LIST.replace("{0}", modlist_path));
        if auto_connect {
            args.push(GAME_ARGS_CONTINUE_SESSION.into());
        }
        args.join(" ")
    }

    /// The connection with this name (`ClientProfileRef.TryGetConnection`, case sensitive).
    pub fn connection(&self, name: &str) -> Option<&ClientConnection> {
        self.client_connections.iter().find(|c| c.name == name)
    }
}

impl Default for ClientProfile {
    fn default() -> Self {
        ClientProfile {
            added_texture_pool: Self::ADDED_TEXTURE_POOL_DEFAULT,
            background_sound: false,
            enable_console_on_hotkey: false,
            console_hotkey: Self::CONSOLE_HOTKEY_DEFAULT.into(),
            configured_internet_speed: Self::CONFIGURED_INTERNET_SPEED_DEFAULT,
            cpu_thread_affinity: Self::CPU_THREAD_AFFINITY_DEFAULT,
            enable_async_scene: false,
            log: false,
            log_filters: CLIENT_LOG_FILTERS_DEFAULT.iter().map(|s| s.to_string()).collect(),
            mount_mods_in_place: false,
            process_priority: Self::PROCESS_PRIORITY_DEFAULT,
            remove_intro_video: false,
            tot_admin_do_not_load_server_list: false,
            ultra_anisotropy: false,
            use_all_cores: false,
            client_connections: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_indented};

    #[test]
    fn old_profiles_receive_safe_defaults() {
        // ConsoleHotkeyChecks: "Old profiles receive safe defaults" and "Persist option and key".
        let old: ClientProfile = from_json_str("{}").unwrap();
        assert!(!old.enable_console_on_hotkey);
        assert_eq!(old.console_hotkey, "Insert");
        let saved =
            ClientProfile { enable_console_on_hotkey: true, console_hotkey: "F10".into(), ..Default::default() };
        let back: ClientProfile = from_json_str(&to_string_indented(&saved).unwrap()).unwrap();
        assert!(back.enable_console_on_hotkey);
        assert_eq!(back.console_hotkey, "F10");
        assert_eq!(back, saved);
    }

    #[test]
    fn defaults() {
        let profile = ClientProfile::default();
        assert_eq!(profile.log_filters.len(), 39);
        assert_eq!(profile.cpu_thread_affinity, 281_474_976_710_655);
        let json = to_string_indented(&profile).unwrap();
        assert!(json.contains("\"CPUThreadAffinity\": 281474976710655"));
        assert!(json.contains("\"ClientConnections\": []"));
    }

    #[test]
    fn client_args_like_csharp() {
        // ConsoleHotkeyChecks: PTC uses the external service argument, mod list quoting and auto-connect.
        let profile = ClientProfile::default();
        for edition in GameEdition::ALL {
            let args = profile.client_args("mods with spaces.txt", true, edition);
            assert_eq!(args.contains("-xls=ext"), edition == GameEdition::EnhancedPtc);
            assert!(args.contains("-modlist=\"mods with spaces.txt\"") && args.ends_with(" -continuesession"));
            let in_place = ClientProfile { mount_mods_in_place: true, ..Default::default() };
            assert!(!in_place.client_args("mods.txt", false, edition).contains("dpcvar"));
        }
        let logged = ClientProfile { log: true, use_all_cores: true, ..Default::default() };
        assert_eq!(
            logged.client_args("m.txt", false, GameEdition::Legacy),
            "-log -useallavailablecores -modlist=\"m.txt\""
        );
    }

    #[test]
    fn connections() {
        let json = r#"{"ClientConnections":[{"Name":"Home","IpAddress":"1.2.3.4","Port":7777,"Password":null}]}"#;
        let profile: ClientProfile = from_json_str(json).unwrap();
        assert_eq!(profile.connection("Home").map(|c| c.port), Some(7777));
        assert!(profile.connection("home").is_none());
    }
}
