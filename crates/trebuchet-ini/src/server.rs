//! INI files of a dedicated server instance, written at every start (port of `YuuIni/YuuIniServerFiles.cs`).
//!
//! As for the client, the reflection over `IniSetting` methods becomes the list [`SERVER_EDITS`]. Files below
//! `ConanSandbox\Saved` are read and written in the profile folder directly (the instance's `Saved` is a junction to
//! it, which Windows' RedirectionGuard refuses to traverse); see [`ServerIniPaths`].

use crate::client::{read_document, strip_saved_prefix, windows_relative, write_log_filters};
use crate::document::IniDocument;
use crate::dotnet::bool_str;
use crate::error::IniError;
use crate::log_filters::server_log_filters_default;
use crate::text::write_ini_text;
use std::path::{Path, PathBuf};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    CVAR_MOUNT_MODS_IN_PLACE, FILE_INI_DEFAULT, FILE_INI_SERVER, INI_SECTION_SYSTEM_SETTINGS,
};

/// `ServerProfile.ThrallMaxRelevantDistanceMaximum`: larger values are written as this.
pub const THRALL_MAX_RELEVANT_DISTANCE_MAXIMUM: i32 = 100_000;

/// Voice chat of the server (`ServerProfile.VoiceChatMode`: `VoiceChatUnchanged = 0`, `VoiceChatDisabled = 1`,
/// `VoiceChatEnabled = 2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoiceChatMode {
    /// Left to the in-game admin panel: `serverVoiceChat` is not touched, the engine overrides are removed.
    #[default]
    Unchanged,
    /// Forced off: `serverVoiceChat=0` and Unreal's voice interface off.
    Disabled,
    /// Forced on: `serverVoiceChat=1`.
    Enabled,
}

impl From<i32> for VoiceChatMode {
    /// The stored number; unknown numbers behave like `Unchanged`, as in the C# comparisons.
    fn from(value: i32) -> Self {
        match value {
            1 => Self::Disabled,
            2 => Self::Enabled,
            _ => Self::Unchanged,
        }
    }
}

impl From<VoiceChatMode> for i32 {
    fn from(mode: VoiceChatMode) -> Self {
        match mode {
            VoiceChatMode::Unchanged => 0,
            VoiceChatMode::Disabled => 1,
            VoiceChatMode::Enabled => 2,
        }
    }
}

/// What the server INI writers read: the fields of `ServerProfile` they use (same names, snake case) plus the
/// edition of the session (`AppSetup.IsEnhanced`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIniSettings {
    /// Edition of the session: mod mounting in place is written for Enhanced only.
    pub edition: GameEdition,
    /// `AdminPassword`.
    pub admin_password: String,
    /// `DisableHighPrecisionMoveTool` (TotAdmin).
    pub disable_high_precision_move_tool: bool,
    /// `EnableBattleEye`.
    pub enable_battle_eye: bool,
    /// `EnableRCon`.
    pub enable_rcon: bool,
    /// `EnableVAC`.
    pub enable_vac: bool,
    /// `GameClientPort`.
    pub game_client_port: i32,
    /// `LogFilters`: `Category=Level` entries for `[Core.Log]`.
    pub log_filters: Vec<String>,
    /// `MaximumTickRate`.
    pub maximum_tick_rate: i32,
    /// `MaxPlayers`.
    pub max_players: i32,
    /// `MountModsInPlace` (Enhanced only).
    pub mount_mods_in_place: bool,
    /// `NoAISpawn`.
    pub no_ai_spawn: bool,
    /// `RConMaxKarma`.
    pub rcon_max_karma: i32,
    /// `RConPassword`.
    pub rcon_password: String,
    /// `RConPort`.
    pub rcon_port: i32,
    /// `ServerName`.
    pub server_name: String,
    /// `ServerPassword`.
    pub server_password: String,
    /// `ServerRegion` (the number the game uses).
    pub server_region: i32,
    /// `SourceQueryPort`.
    pub source_query_port: i32,
    /// `SudoSuperAdmins`: Steam IDs for ModAdmin's super admins.
    pub sudo_super_admins: Vec<String>,
    /// `ThrallMaxRelevantDistance` in game units; 0 (or less) writes nothing.
    pub thrall_max_relevant_distance: i32,
    /// `VoiceChatMode`.
    pub voice_chat_mode: VoiceChatMode,
}

impl Default for ServerIniSettings {
    /// The defaults of a new `ServerProfile`, Legacy edition.
    fn default() -> Self {
        Self {
            edition: GameEdition::default(),
            admin_password: String::new(),
            disable_high_precision_move_tool: false,
            enable_battle_eye: false,
            enable_rcon: false,
            enable_vac: false,
            game_client_port: 7777,
            log_filters: server_log_filters_default(),
            maximum_tick_rate: 30,
            max_players: 30,
            mount_mods_in_place: false,
            no_ai_spawn: false,
            rcon_max_karma: 60,
            rcon_password: String::new(),
            rcon_port: 25575,
            server_name: "Conan Exiles Dedicated Server".to_string(),
            server_password: String::new(),
            server_region: 0,
            source_query_port: 27015,
            sudo_super_admins: Vec::new(),
            thrall_max_relevant_distance: 0,
            voice_chat_mode: VoiceChatMode::Unchanged,
        }
    }
}

/// A file the server INI writers edit (the targets of the `IniSetting` attributes of `YuuIniServerFiles`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerIniFile {
    /// `ConanSandbox\Saved\Config\WindowsServer\Engine.ini`.
    Engine,
    /// `ConanSandbox\Saved\Config\WindowsServer\Game.ini`.
    Game,
    /// `ConanSandbox\Saved\Config\WindowsServer\ServerSettings.ini`.
    ServerSettings,
    /// `ConanSandbox\Config\DefaultEngine.ini` of the instance.
    DefaultEngine,
}

impl ServerIniFile {
    /// Path relative to the instance folder in the Windows form of the C# constants (`IniSettingAttribute.Path`),
    /// e.g. `ConanSandbox\Saved\Config\WindowsServer\Engine.ini`.
    pub fn relative_path(self) -> String {
        match self {
            Self::Engine => FILE_INI_SERVER.replace("{0}", "Engine"),
            Self::Game => FILE_INI_SERVER.replace("{0}", "Game"),
            Self::ServerSettings => FILE_INI_SERVER.replace("{0}", "ServerSettings"),
            Self::DefaultEngine => FILE_INI_DEFAULT.replace("{0}", "Engine"),
        }
    }
}

/// Signature of an INI edit: the C# methods `(AppSetup, ServerProfile, IniDocument)`.
pub type ServerEdit = fn(&ServerIniSettings, &mut IniDocument) -> Result<(), IniError>;

/// Every edit applied at a server start with the file it edits, in the order of the C# methods.
pub const SERVER_EDITS: [(ServerIniFile, ServerEdit); 8] = [
    (ServerIniFile::Engine, apply_ai_spawn),
    (ServerIniFile::Engine, apply_engine_settings),
    (ServerIniFile::Game, apply_game_settings),
    (ServerIniFile::ServerSettings, apply_server_settings),
    (ServerIniFile::Engine, apply_voice_settings),
    (ServerIniFile::Engine, apply_thrall_distance),
    (ServerIniFile::Engine, apply_mod_mounting),
    (ServerIniFile::DefaultEngine, apply_sudo_settings),
];

/// Physical paths of every file a server start edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerIniPaths {
    /// `<profile>\Config\WindowsServer\Engine.ini`.
    pub engine: PathBuf,
    /// `<profile>\Config\WindowsServer\Game.ini`.
    pub game: PathBuf,
    /// `<profile>\Config\WindowsServer\ServerSettings.ini`.
    pub server_settings: PathBuf,
    /// `<instance>\ConanSandbox\Config\DefaultEngine.ini`.
    pub default_engine: PathBuf,
}

impl ServerIniPaths {
    /// Paths for an instance folder (`Instance_N`, reparse points resolved by the OS layer if needed) and the folder
    /// of the server save that the instance's `Saved` points at (`ResolveServerAbsolutePath`): paths starting with
    /// `ConanSandbox\Saved\` go to the profile folder.
    pub fn new(instance_folder: &Path, profile_folder: &Path) -> Self {
        let file = |file: ServerIniFile| {
            let relative = file.relative_path();
            match strip_saved_prefix(&relative) {
                Some(rest) => windows_relative(profile_folder, rest),
                None => windows_relative(instance_folder, &relative),
            }
        };
        Self {
            engine: file(ServerIniFile::Engine),
            game: file(ServerIniFile::Game),
            server_settings: file(ServerIniFile::ServerSettings),
            default_engine: file(ServerIniFile::DefaultEngine),
        }
    }

    /// The path of one of the edited files.
    pub fn path(&self, file: ServerIniFile) -> &Path {
        match file {
            ServerIniFile::Engine => &self.engine,
            ServerIniFile::Game => &self.game,
            ServerIniFile::ServerSettings => &self.server_settings,
            ServerIniFile::DefaultEngine => &self.default_engine,
        }
    }
}

/// Path of a server INI (`Engine`, `Game`, `ServerSettings`) in a save folder: `<folder>\Config\WindowsServer\<name>.ini`
/// (`YuuIniServerFiles.GetServerIniPath`). Also the files the console editor opens.
pub fn server_ini_path(profile_folder: &Path, ini_name: &str) -> PathBuf {
    let relative = FILE_INI_SERVER.replace("{0}", ini_name);
    let rest = strip_saved_prefix(&relative).unwrap_or(&relative);
    windows_relative(profile_folder, rest)
}

/// Writes every server INI before a start (`YuuIniServerFiles.WriteIni`): each file of [`SERVER_EDITS`] is read
/// (missing: empty), parsed, edited, its duplicate sections merged, and written back as UTF-8 without BOM. A file that
/// does not parse stops everything before the first write.
pub fn write_server_ini(settings: &ServerIniSettings, paths: &ServerIniPaths) -> Result<(), IniError> {
    let mut documents: Vec<(ServerIniFile, IniDocument)> = Vec::new();
    for (file, edit) in SERVER_EDITS {
        let index = match documents.iter().position(|(known, _)| *known == file) {
            Some(index) => index,
            None => {
                documents.push((file, read_document(paths.path(file))?));
                documents.len() - 1
            }
        };
        edit(settings, &mut documents[index].1)?;
    }
    for (file, document) in &mut documents {
        document.merge_duplicate_sections();
        write_ini_text(paths.path(*file), &document.to_string())?;
    }
    Ok(())
}

/// Engine.ini: `[/Script/ConanSandbox.SystemSettings] dw.EnableAISpawning` and `dw.EnableInitialAISpawningPass`,
/// `0` with NoAISpawn, else `1` (`YuuIniServerFiles.ApplyAiSpawn`).
pub fn apply_ai_spawn(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let value = if settings.no_ai_spawn { "0" } else { "1" };
    let section = document.get_or_add_section("/Script/ConanSandbox.SystemSettings")?;
    section.set_parameter("dw.EnableAISpawning", value)?;
    section.set_parameter("dw.EnableInitialAISpawningPass", value)
}

/// Engine.ini: name, password, ports, tick rate and log filters (`YuuIniServerFiles.ApplyEngineSettings`). A
/// leftover `bUseBuildIdOverride`/`BuildIdOverride` is removed (it hides the server from up-to-date clients).
pub fn apply_engine_settings(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let section = document.get_or_add_section("OnlineSubsystem")?;
    section.set_parameter("ServerName", settings.server_name.as_str())?;
    section.set_parameter("ServerPassword", settings.server_password.as_str())?;

    document.get_or_add_section("URL")?.set_parameter("Port", settings.game_client_port.to_string())?;

    let section = document.get_or_add_section("OnlineSubsystemSteam")?;
    section.set_parameter("GameServerQueryPort", settings.source_query_port.to_string())?;
    section.remove_parameters("bUseBuildIdOverride");
    section.remove_parameters("BuildIdOverride");

    document
        .get_or_add_section("/Script/OnlineSubsystemUtils.IpNetDriver")?
        .set_parameter("NetServerMaxTickRate", settings.maximum_tick_rate.to_string())?;

    document.get_or_add_section("Core.Log")?.clear_parameters();
    write_log_filters(document, &settings.log_filters)
}

/// Game.ini: `[/Script/Engine.GameSession] MaxPlayers` and the `[RconPlugin]` keys (`YuuIniServerFiles.ApplyGameSettings`).
pub fn apply_game_settings(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    document
        .get_or_add_section("/Script/Engine.GameSession")?
        .set_parameter("MaxPlayers", settings.max_players.to_string())?;

    let section = document.get_or_add_section("RconPlugin")?;
    section.set_parameter("RconEnabled", bool_str(settings.enable_rcon))?;
    section.set_parameter("RconPort", settings.rcon_port.to_string())?;
    section.set_parameter("RconPassword", settings.rcon_password.as_str())?;
    section.set_parameter("RconMaxKarma", settings.rcon_max_karma.to_string())
}

/// ServerSettings.ini: region, admin password, BattlEye, VAC, and `serverVoiceChat` only when voice chat is forced
/// (the key of the in-game admin panel's toggle) (`YuuIniServerFiles.ApplyServerSettings`).
pub fn apply_server_settings(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let section = document.get_or_add_section("ServerSettings")?;
    section.set_parameter("serverRegion", settings.server_region.to_string())?;
    section.set_parameter("AdminPassword", settings.admin_password.as_str())?;
    section.set_parameter("IsBattlEyeEnabled", bool_str(settings.enable_battle_eye))?;
    section.set_parameter("IsVACEnabled", bool_str(settings.enable_vac))?;
    match settings.voice_chat_mode {
        VoiceChatMode::Disabled => section.set_parameter("serverVoiceChat", "0"),
        VoiceChatMode::Enabled => section.set_parameter("serverVoiceChat", "1"),
        VoiceChatMode::Unchanged => Ok(()),
    }
}

/// Engine.ini: voice completely off also disables Unreal's voice interface (`[Voice] bEnabled=False`,
/// `[OnlineSubsystem] bHasVoiceEnabled=False`); the other modes remove both (`YuuIniServerFiles.ApplyVoiceSettings`).
pub fn apply_voice_settings(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let disabled = (settings.voice_chat_mode == VoiceChatMode::Disabled).then_some("False");
    set_or_remove(document, "Voice", "bEnabled", disabled)?;
    set_or_remove(document, "OnlineSubsystem", "bHasVoiceEnabled", disabled)
}

/// Engine.ini: `[SystemSettings] dw.ThrallMaxRelevantDistance`, capped at 100000; 0 or less removes the line so
/// the game keeps its own value (`YuuIniServerFiles.ApplyThrallDistance`).
pub fn apply_thrall_distance(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let distance = settings.thrall_max_relevant_distance;
    let value = (distance > 0).then(|| distance.min(THRALL_MAX_RELEVANT_DISTANCE_MAXIMUM).to_string());
    set_or_remove(document, INI_SECTION_SYSTEM_SETTINGS, "dw.ThrallMaxRelevantDistance", value.as_deref())
}

/// Engine.ini: `[SystemSettings] dw.MountModsInPlace=1` for Enhanced with the option on; otherwise the line is
/// removed, also one written by hand (`YuuIniServerFiles.ApplyModMounting`).
pub fn apply_mod_mounting(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let enabled = settings.edition.is_enhanced() && settings.mount_mods_in_place;
    set_or_remove(document, INI_SECTION_SYSTEM_SETTINGS, CVAR_MOUNT_MODS_IN_PLACE, enabled.then_some("1"))
}

/// Instance `DefaultEngine.ini`: ModAdmin's `+SuperAdminSteamIDs` (inserted at the top, so in reverse order; the
/// whole section goes when the list is empty) and TotAdmin's `DisableHighPrecisionMoveTool`
/// (`YuuIniServerFiles.ApplySudoSettings`).
pub fn apply_sudo_settings(settings: &ServerIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    const AUTH: &str = "/Game/Mods/ModAdmin/Auth/EA_MC_Auth.EA_MC_Auth_C";
    let section = document.get_or_add_section(AUTH)?;
    section.remove_parameters("+SuperAdminSteamIDs");
    if settings.sudo_super_admins.is_empty() {
        document.remove_section(AUTH);
    } else {
        for id in &settings.sudo_super_admins {
            section.insert_parameter(0, "+SuperAdminSteamIDs", id.as_str())?;
        }
    }
    document
        .get_or_add_section("/Game/Mods/TotAdmin/Tot_AC_Buildable_RPC.Tot_AC_Buildable_RPC_C")?
        .set_parameter("DisableHighPrecisionMoveTool", bool_str(settings.disable_high_precision_move_tool))
}

/// `YuuIniServerFiles.SetOrRemove`: sets the key, or removes it and then the section if no parameter is left
/// (a missing section is created and removed again, so it stays missing).
fn set_or_remove(document: &mut IniDocument, section: &str, key: &str, value: Option<&str>) -> Result<(), IniError> {
    let target = document.get_or_add_section(section)?;
    if let Some(value) = value {
        return target.set_parameter(key, value);
    }
    target.remove_parameters(key);
    if target.parameter_count() == 0 {
        document.remove_section(section);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn parse(text: &str) -> IniDocument {
        IniDocument::parse(text).expect("valid ini")
    }

    /// `ServerIniChecks.Text`: Yuu.Ini's spacer removed.
    fn text(document: &IniDocument) -> String {
        document.to_string().replace(" = ", "=").replace(" =", "=")
    }

    fn enhanced() -> ServerIniSettings {
        ServerIniSettings { edition: GameEdition::Enhanced, ..ServerIniSettings::default() }
    }

    /// ServerIniChecks: thrall distance.
    #[test]
    fn thrall_distance() {
        let mut profile = enhanced();
        let mut ini = parse("[OnlineSubsystem]\nServerName=Test\n");
        apply_thrall_distance(&profile, &mut ini).expect("edit");
        let t = text(&ini);
        assert!(
            !t.contains("SystemSettings")
                && !t.contains("dw.ThrallMaxRelevantDistance")
                && t.contains("ServerName=Test")
        );

        profile.thrall_max_relevant_distance = 1300;
        apply_thrall_distance(&profile, &mut ini).expect("edit");
        let t = text(&ini);
        assert!(
            t.contains("[SystemSettings]")
                && t.contains("dw.ThrallMaxRelevantDistance=1300")
                && t.contains("ServerName=Test")
        );

        profile.thrall_max_relevant_distance = 2600;
        apply_thrall_distance(&profile, &mut ini).expect("edit");
        let t = text(&ini);
        assert!(t.contains("dw.ThrallMaxRelevantDistance=2600") && !t.contains("=1300"));
        assert_eq!(t.split("dw.ThrallMaxRelevantDistance").count(), 2, "one line");

        profile.thrall_max_relevant_distance = 5_000_000;
        apply_thrall_distance(&profile, &mut ini).expect("edit");
        assert!(text(&ini).contains("dw.ThrallMaxRelevantDistance=100000"), "capped");

        profile.thrall_max_relevant_distance = -5;
        apply_thrall_distance(&profile, &mut ini).expect("edit");
        let t = text(&ini);
        assert!(
            !t.contains("dw.ThrallMaxRelevantDistance")
                && !t.contains("SystemSettings")
                && t.contains("ServerName=Test")
        );

        let mut own = parse("[SystemSettings]\nnet.MaxRepArraySize=65535\ndw.ThrallMaxRelevantDistance=900\n");
        apply_thrall_distance(&enhanced(), &mut own).expect("edit");
        let t = text(&own);
        assert!(
            t.contains("net.MaxRepArraySize=65535")
                && !t.contains("dw.ThrallMaxRelevantDistance")
                && t.contains("[SystemSettings]")
        );

        let mut other = parse("[SystemSettings]\nnet.MaxRepArraySize=65535\n");
        let profile = ServerIniSettings { thrall_max_relevant_distance: 1300, ..enhanced() };
        apply_thrall_distance(&profile, &mut other).expect("edit");
        let t = text(&other);
        assert!(t.contains("net.MaxRepArraySize=65535") && t.contains("dw.ThrallMaxRelevantDistance=1300"));
        assert_eq!(t.split("[SystemSettings]").count(), 2, "joins the existing section");

        // It is one of the edits of every start, in the Engine.ini of the server (WindowsServer), not of the client.
        let (file, _) = SERVER_EDITS[5];
        assert_eq!(file, ServerIniFile::Engine);
        assert!(file.relative_path().ends_with("Engine.ini") && file.relative_path().contains("WindowsServer"));
    }

    /// ServerIniChecks: mounting the mods in place next to the thrall distance, Enhanced only.
    #[test]
    fn mod_mounting() {
        let mut mounting = parse("[OnlineSubsystem]\nServerName=Test\n");
        apply_mod_mounting(&enhanced(), &mut mounting).expect("edit");
        assert!(!text(&mounting).contains("SystemSettings"), "off by default");

        let both = ServerIniSettings { mount_mods_in_place: true, thrall_max_relevant_distance: 1300, ..enhanced() };
        apply_mod_mounting(&both, &mut mounting).expect("edit");
        apply_thrall_distance(&both, &mut mounting).expect("edit");
        apply_mod_mounting(&both, &mut mounting).expect("edit");
        let t = text(&mounting);
        assert!(t.contains("dw.MountModsInPlace=1") && t.contains("dw.ThrallMaxRelevantDistance=1300"));
        assert_eq!(t.split("[SystemSettings]").count(), 2);
        assert_eq!(t.split("dw.MountModsInPlace").count(), 2);

        let only_mounting = ServerIniSettings { mount_mods_in_place: true, ..enhanced() };
        apply_thrall_distance(&only_mounting, &mut mounting).expect("edit");
        let t = text(&mounting);
        assert!(t.contains("dw.MountModsInPlace=1") && !t.contains("ThrallMaxRelevantDistance"));

        let mut by_hand = parse("[SystemSettings]\ndw.ThrallMaxRelevantDistance = 1300\ndw.MountModsInPlace = 1\n");
        apply_mod_mounting(&enhanced(), &mut by_hand).expect("edit");
        let t = text(&by_hand);
        assert!(!t.contains("MountModsInPlace") && t.contains("dw.ThrallMaxRelevantDistance=1300"));

        let mut legacy = parse("[OnlineSubsystem]\nServerName=Test\n");
        let legacy_on = ServerIniSettings { mount_mods_in_place: true, ..ServerIniSettings::default() };
        apply_mod_mounting(&legacy_on, &mut legacy).expect("edit");
        assert!(!text(&legacy).contains("MountModsInPlace"), "a Legacy server never gets the setting");
    }

    /// ServerStabilityChecks: voice chat.
    #[test]
    fn voice_chat() {
        let mut profile = ServerIniSettings { voice_chat_mode: VoiceChatMode::Disabled, ..enhanced() };
        let mut settings_ini = parse("[ServerSettings]\nserverVoiceChat=1\n");
        let mut engine_ini = parse("[OnlineSubsystem]\nServerName=Test\n");
        apply_server_settings(&profile, &mut settings_ini).expect("edit");
        apply_voice_settings(&profile, &mut engine_ini).expect("edit");
        let (settings_text, engine_text) = (text(&settings_ini), text(&engine_ini));
        assert!(settings_text.contains("serverVoiceChat=0") && engine_text.contains("bHasVoiceEnabled=False"));
        assert!(engine_text.contains("[Voice]") && engine_text.contains("bEnabled=False"));

        profile.voice_chat_mode = VoiceChatMode::Unchanged;
        apply_server_settings(&profile, &mut settings_ini).expect("edit");
        apply_voice_settings(&profile, &mut engine_ini).expect("edit");
        let (settings_text, engine_text) = (text(&settings_ini), text(&engine_ini));
        assert!(settings_text.contains("serverVoiceChat=0"), "unchanged keeps the admin panel value");
        assert!(!engine_text.contains("bHasVoiceEnabled") && !engine_text.contains("[Voice]"));
        assert!(engine_text.contains("ServerName=Test"));

        profile.voice_chat_mode = VoiceChatMode::Enabled;
        apply_server_settings(&profile, &mut settings_ini).expect("edit");
        assert!(text(&settings_ini).contains("serverVoiceChat=1"));

        assert_eq!(VoiceChatMode::from(1), VoiceChatMode::Disabled);
        assert_eq!(VoiceChatMode::from(7), VoiceChatMode::Unchanged);
        assert_eq!(i32::from(VoiceChatMode::Enabled), 2);
    }

    #[test]
    fn engine_settings_and_build_id_override() {
        let mut engine = parse(
            "[OnlineSubsystemSteam]\nbUseBuildIdOverride=True\nBuildIdOverride=123\nbVACEnabled=0\n\
             [Core.Log]\nOld=Error\n; mine\n",
        );
        let profile = ServerIniSettings {
            server_name: "My Server".into(),
            server_password: String::new(),
            game_client_port: 7790,
            source_query_port: 27100,
            maximum_tick_rate: 60,
            log_filters: vec!["LogA=critical".into(), "NoLevel".into(), "NoLevel=".into()],
            ..ServerIniSettings::default()
        };
        apply_engine_settings(&profile, &mut engine).expect("edit");
        assert_eq!(
            engine.to_string(),
            "[OnlineSubsystemSteam]\nGameServerQueryPort = 27100\nbVACEnabled = 0\n[Core.Log]\n; mine\nLogA = Fatal\n\
             [OnlineSubsystem]\nServerPassword =\nServerName = My Server\n[URL]\nPort = 7790\n\
             [/Script/OnlineSubsystemUtils.IpNetDriver]\nNetServerMaxTickRate = 60\n"
        );

        let no_filters = ServerIniSettings { log_filters: Vec::new(), ..profile };
        apply_engine_settings(&no_filters, &mut engine).expect("edit");
        assert!(!engine.to_string().contains("Core.Log"));
    }

    #[test]
    fn game_settings_ai_and_sudo() {
        let mut game = IniDocument::new();
        let profile = ServerIniSettings {
            enable_rcon: true,
            rcon_password: "secret".into(),
            no_ai_spawn: true,
            sudo_super_admins: vec!["111".into(), "222".into()],
            disable_high_precision_move_tool: true,
            ..ServerIniSettings::default()
        };
        apply_game_settings(&profile, &mut game).expect("edit");
        assert_eq!(
            game.to_string(),
            "[/Script/Engine.GameSession]\nMaxPlayers = 30\n[RconPlugin]\nRconMaxKarma = 60\nRconPassword = secret\n\
             RconPort = 25575\nRconEnabled = True\n"
        );

        let mut engine = IniDocument::new();
        apply_ai_spawn(&profile, &mut engine).expect("edit");
        assert_eq!(
            engine.to_string(),
            "[/Script/ConanSandbox.SystemSettings]\ndw.EnableInitialAISpawningPass = 0\ndw.EnableAISpawning = 0\n"
        );

        let mut default_engine =
            parse("[/Game/Mods/ModAdmin/Auth/EA_MC_Auth.EA_MC_Auth_C]\n+SuperAdminSteamIDs=999\nOther=1\n");
        apply_sudo_settings(&profile, &mut default_engine).expect("edit");
        assert_eq!(
            default_engine.to_string(),
            "[/Game/Mods/ModAdmin/Auth/EA_MC_Auth.EA_MC_Auth_C]\n+SuperAdminSteamIDs = 222\n+SuperAdminSteamIDs = 111\n\
             Other = 1\n[/Game/Mods/TotAdmin/Tot_AC_Buildable_RPC.Tot_AC_Buildable_RPC_C]\n\
             DisableHighPrecisionMoveTool = True\n"
        );
        apply_sudo_settings(&ServerIniSettings::default(), &mut default_engine).expect("edit");
        assert_eq!(
            default_engine.to_string(),
            "[/Game/Mods/TotAdmin/Tot_AC_Buildable_RPC.Tot_AC_Buildable_RPC_C]\nDisableHighPrecisionMoveTool = False\n",
            "an empty list removes the whole section"
        );
    }

    #[test]
    fn paths_go_to_the_profile_folder() {
        let instance = Path::new("data").join("Instance_0");
        let profile = Path::new("profiles").join("Main");
        let paths = ServerIniPaths::new(&instance, &profile);
        let config = profile.join("Config").join("WindowsServer");
        assert_eq!(paths.engine, config.join("Engine.ini"));
        assert_eq!(paths.game, config.join("Game.ini"));
        assert_eq!(paths.server_settings, config.join("ServerSettings.ini"));
        assert_eq!(paths.default_engine, instance.join("ConanSandbox").join("Config").join("DefaultEngine.ini"));
        assert_eq!(server_ini_path(&profile, "Engine"), paths.engine);
        assert_eq!(ServerIniFile::Game.relative_path(), r"ConanSandbox\Saved\Config\WindowsServer\Game.ini");
    }

    #[test]
    fn start_write_produces_every_file() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = ServerIniPaths::new(&root.path().join("Instance_0"), &root.path().join("profile"));
        fs::create_dir_all(paths.engine.parent().expect("folder")).expect("folder");
        fs::write(&paths.engine, "[]\nStray=1\n[URL]\nPort=1\n[URL]\nMap=x\n").expect("engine");
        let profile = ServerIniSettings {
            edition: GameEdition::Enhanced,
            mount_mods_in_place: true,
            thrall_max_relevant_distance: 1300,
            log_filters: vec!["LogOnlineSubsystemFls=Fatal".into()],
            ..ServerIniSettings::default()
        };
        write_server_ini(&profile, &paths).expect("write");
        let read = |path: &Path| fs::read_to_string(path).expect("written");
        assert_eq!(
            read(&paths.engine),
            "Stray = 1\n[URL]\nPort = 7777\nMap = x\n[/Script/ConanSandbox.SystemSettings]\n\
             dw.EnableInitialAISpawningPass = 1\ndw.EnableAISpawning = 1\n[OnlineSubsystem]\n\
             ServerPassword =\nServerName = Conan Exiles Dedicated Server\n[OnlineSubsystemSteam]\n\
             GameServerQueryPort = 27015\n[/Script/OnlineSubsystemUtils.IpNetDriver]\nNetServerMaxTickRate = 30\n\
             [Core.Log]\nLogOnlineSubsystemFls = Fatal\n[SystemSettings]\ndw.MountModsInPlace = 1\n\
             dw.ThrallMaxRelevantDistance = 1300\n"
        );
        assert_eq!(
            read(&paths.server_settings),
            "[ServerSettings]\nIsVACEnabled = False\nIsBattlEyeEnabled = False\nAdminPassword =\nserverRegion = 0\n"
        );
        assert!(read(&paths.game).contains("RconEnabled = False"));
        assert!(read(&paths.default_engine).contains("DisableHighPrecisionMoveTool = False"));
        assert!(!read(&paths.default_engine).contains("SuperAdminSteamIDs"));
        assert!(!root.path().join("Instance_0").join("ConanSandbox").join("Saved").exists(), "nothing through Saved");
    }
}
