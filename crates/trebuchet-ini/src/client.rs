//! INI files of the game client, written at every launch (port of `YuuIni/YuuIniClientFiles.cs`).
//!
//! The C# class finds its edits by reflection over methods marked with `IniSettingAttribute`; here they are listed in
//! [`CLIENT_EDITS`] in the declaration order of the C# methods, each with the file it edits. Paths are taken already
//! resolved ([`ClientIniPaths`]): following the junction chain behind `ConanSandbox\Saved` (RedirectionGuard, error
//! 448) is the job of the OS layer.

use crate::console_hotkey;
use crate::document::IniDocument;
use crate::dotnet::bool_str;
use crate::error::IniError;
use crate::log_filters::{self, CLIENT_LOG_FILTERS_DEFAULT};
use crate::text::{read_ini_text, write_ini_text};
use std::path::{Path, PathBuf};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    CVAR_MOUNT_MODS_IN_PLACE, FILE_INI_DEFAULT, FILE_INI_USER, FOLDER_GAME_SAVE, INI_SECTION_SYSTEM_SETTINGS,
};

/// `ClientProfile.ConfiguredInternetSpeedDefault`, written outside experiment mode.
pub const CONFIGURED_INTERNET_SPEED_DEFAULT: i32 = 50_000;
/// `ClientProfile.EnableAsyncSceneDefault`, written outside experiment mode.
pub const ENABLE_ASYNC_SCENE_DEFAULT: bool = false;

/// What the client INI writers read: the fields of `ClientProfile` they use (same names, snake case) plus the session
/// (`AppSetup.Edition`, `AppSetup.Experiment`) and the server to join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIniSettings {
    /// Edition of the session (`AppSetup.Edition`): selects the user INI folder and allows mod mounting in place.
    pub edition: GameEdition,
    /// Experiment mode (`--experiment`, `AppSetup.Experiment`): only then are the experimental profile values written.
    pub experiment: bool,
    /// `AddedTexturePool`: added to 1500 for `r.Streaming.PoolSize`.
    pub added_texture_pool: i32,
    /// `BackgroundSound`: keep the sound when the game is not focused.
    pub background_sound: bool,
    /// `EnableConsoleOnHotkey`: edit Input.ini so the console opens on [`Self::console_hotkey`].
    pub enable_console_on_hotkey: bool,
    /// `ConsoleHotkey`: one of [`console_hotkey::SUPPORTED_KEYS`].
    pub console_hotkey: String,
    /// `ConfiguredInternetSpeed` (experimental).
    pub configured_internet_speed: i32,
    /// `EnableAsyncScene` (experimental).
    pub enable_async_scene: bool,
    /// `LogFilters`: `Category=Level` entries for `[Core.Log]`.
    pub log_filters: Vec<String>,
    /// `MountModsInPlace` (Enhanced only).
    pub mount_mods_in_place: bool,
    /// `RemoveIntroVideo`.
    pub remove_intro_video: bool,
    /// `TotAdminDoNotLoadServerList`.
    pub tot_admin_do_not_load_server_list: bool,
    /// `UltraAnisotropy`.
    pub ultra_anisotropy: bool,
    /// Server to join at start (`WriteLastConnection`); validate it first, like `Launcher.IsAutoConnectInfoValid`.
    pub auto_connect: Option<ClientConnection>,
}

impl Default for ClientIniSettings {
    /// The defaults of a new `ClientProfile`, Legacy edition, no experiment, no auto-connect.
    fn default() -> Self {
        Self {
            edition: GameEdition::default(),
            experiment: false,
            added_texture_pool: 0,
            background_sound: false,
            enable_console_on_hotkey: false,
            console_hotkey: console_hotkey::DEFAULT_HOTKEY.to_string(),
            configured_internet_speed: CONFIGURED_INTERNET_SPEED_DEFAULT,
            enable_async_scene: ENABLE_ASYNC_SCENE_DEFAULT,
            log_filters: CLIENT_LOG_FILTERS_DEFAULT.iter().map(|filter| filter.to_string()).collect(),
            mount_mods_in_place: false,
            remove_intro_video: false,
            tot_admin_do_not_load_server_list: false,
            ultra_anisotropy: false,
            auto_connect: None,
        }
    }
}

/// The server the game joins at its start (the fields of `ClientConnection` that `WriteLastConnection` reads).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientConnection {
    /// `IpAddress`.
    pub ip_address: String,
    /// `Port`.
    pub port: i32,
    /// `Password`.
    pub password: String,
}

/// A file the client INI writers edit (the targets of the `IniSetting` attributes of `YuuIniClientFiles`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClientIniFile {
    /// `ConanSandbox\Config\DefaultEngine.ini` of the install folder.
    DefaultEngine,
    /// User `GraniteBaking.ini`.
    GraniteBaking,
    /// `ConanSandbox\Config\DefaultGame.ini` of the install folder.
    DefaultGame,
    /// User `Engine.ini`.
    UserEngine,
    /// `ConanSandbox\Config\DefaultScalability.ini` of the install folder.
    DefaultScalability,
    /// User `Game.ini`.
    UserGame,
}

impl ClientIniFile {
    /// Path template and name of the attribute (`IniSetting(Constants.FileIniDefault, "Engine")`).
    fn template(self) -> (&'static str, &'static str) {
        match self {
            Self::DefaultEngine => (FILE_INI_DEFAULT, "Engine"),
            Self::GraniteBaking => (FILE_INI_USER, "GraniteBaking"),
            Self::DefaultGame => (FILE_INI_DEFAULT, "Game"),
            Self::UserEngine => (FILE_INI_USER, "Engine"),
            Self::DefaultScalability => (FILE_INI_DEFAULT, "Scalability"),
            Self::UserGame => (FILE_INI_USER, "Game"),
        }
    }

    /// Path relative to the client folder in the Windows form of the C# constants, user files in the edition's folder
    /// (`ResolveClientIniPath`: `WindowsNoEditor` for Legacy, `Windows` for Enhanced), e.g.
    /// `ConanSandbox\Saved\Config\Windows\Engine.ini`.
    pub fn relative_path(self, edition: GameEdition) -> String {
        let (template, name) = self.template();
        let template = if template == FILE_INI_USER { edition.file_ini_user() } else { template };
        template.replace("{0}", name)
    }

    /// True for the files below `ConanSandbox\Saved` (the profile folder behind the junction).
    pub fn is_user_file(self) -> bool {
        self.template().0 == FILE_INI_USER
    }
}

/// Signature of an INI edit: the C# methods `(AppSetup, ClientProfile, IniDocument)`.
pub type ClientEdit = fn(&ClientIniSettings, &mut IniDocument) -> Result<(), IniError>;

/// Every edit applied at a launch with the file it edits, in the order of the C# methods.
pub const CLIENT_EDITS: [(ClientIniFile, ClientEdit); 7] = [
    (ClientIniFile::DefaultEngine, default_engine),
    (ClientIniFile::GraniteBaking, granite),
    (ClientIniFile::DefaultGame, skip_movies),
    (ClientIniFile::UserEngine, sound_settings),
    (ClientIniFile::UserEngine, mod_mounting),
    (ClientIniFile::DefaultScalability, ultra_setting),
    (ClientIniFile::UserGame, user_game_setting),
];

/// Physical paths of every file the client launch edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIniPaths {
    /// `<client>\ConanSandbox\Config\DefaultEngine.ini`.
    pub default_engine: PathBuf,
    /// `<client>\ConanSandbox\Config\DefaultGame.ini`.
    pub default_game: PathBuf,
    /// `<client>\ConanSandbox\Config\DefaultScalability.ini`.
    pub default_scalability: PathBuf,
    /// User `Engine.ini`.
    pub user_engine: PathBuf,
    /// User `Game.ini` (also the auto-connect target).
    pub user_game: PathBuf,
    /// User `GraniteBaking.ini`.
    pub user_granite_baking: PathBuf,
    /// User `Input.ini` (console hotkey).
    pub user_input: PathBuf,
}

impl ClientIniPaths {
    /// Paths for a client install folder and the physical folder behind its `ConanSandbox\Saved` (the junction chain
    /// resolved by the OS layer, like `ResolveClientAbsolutePath`). User files go to `<saved>\Config\WindowsNoEditor`
    /// (Legacy) or `<saved>\Config\Windows` (Enhanced).
    pub fn new(client_folder: &Path, saved_folder: &Path, edition: GameEdition) -> Self {
        let file = |file: ClientIniFile| locate(client_folder, saved_folder, &file.relative_path(edition));
        Self {
            default_engine: file(ClientIniFile::DefaultEngine),
            default_game: file(ClientIniFile::DefaultGame),
            default_scalability: file(ClientIniFile::DefaultScalability),
            user_engine: file(ClientIniFile::UserEngine),
            user_game: file(ClientIniFile::UserGame),
            user_granite_baking: file(ClientIniFile::GraniteBaking),
            user_input: locate(client_folder, saved_folder, &edition.file_ini_user().replace("{0}", "Input")),
        }
    }

    /// Paths when `ConanSandbox\Saved` of the client is used as it is (no junction to follow).
    pub fn unresolved(client_folder: &Path, edition: GameEdition) -> Self {
        Self::new(client_folder, &windows_relative(client_folder, FOLDER_GAME_SAVE), edition)
    }

    /// The path of one of the edited files.
    pub fn path(&self, file: ClientIniFile) -> &Path {
        match file {
            ClientIniFile::DefaultEngine => &self.default_engine,
            ClientIniFile::GraniteBaking => &self.user_granite_baking,
            ClientIniFile::DefaultGame => &self.default_game,
            ClientIniFile::UserEngine => &self.user_engine,
            ClientIniFile::DefaultScalability => &self.default_scalability,
            ClientIniFile::UserGame => &self.user_game,
        }
    }
}

/// Writes every client INI before a launch (`YuuIniClientFiles.WriteIni`, then `WriteLastConnection` when
/// [`ClientIniSettings::auto_connect`] is set, as `Launcher.CatapultClientProcess` does).
///
/// 1. With the console hotkey on, Input.ini is edited first (textually, see [`console_hotkey::ensure_file`]); off,
///    Input.ini is not touched.
/// 2. Each file of [`CLIENT_EDITS`] is read (missing: empty), parsed, edited, its duplicate sections merged, and
///    written back as UTF-8 without BOM. Files are rewritten even when nothing changed, as in C#. A file that does
///    not parse stops everything before the first write.
pub fn write_client_ini(settings: &ClientIniSettings, paths: &ClientIniPaths) -> Result<(), IniError> {
    if settings.enable_console_on_hotkey {
        console_hotkey::ensure_file(&paths.user_input, &settings.console_hotkey)?;
    }

    let mut documents: Vec<(ClientIniFile, IniDocument)> = Vec::new();
    for (file, edit) in CLIENT_EDITS {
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

    if let Some(connection) = &settings.auto_connect {
        write_last_connection(&paths.user_game, connection)?;
    }
    Ok(())
}

/// Makes the game join a server at its start (`YuuIniClientFiles.WriteLastConnection`): user `Game.ini`
/// `[SavedServers] LastConnected=<ip>:<port>`, `LastPassword=<password>` and
/// `[SavedCoopData] StartedListenServerSession=False`. Duplicate sections are not merged here, as in C#.
pub fn write_last_connection(game_ini: &Path, connection: &ClientConnection) -> Result<(), IniError> {
    let mut document = read_document(game_ini)?;
    let saved_servers = document.get_or_add_section("SavedServers")?;
    saved_servers.set_parameter("LastConnected", format!("{}:{}", connection.ip_address, connection.port))?;
    saved_servers.set_parameter("LastPassword", connection.password.as_str())?;
    document.get_or_add_section("SavedCoopData")?.set_parameter("StartedListenServerSession", "False")?;
    write_ini_text(game_ini, &document.to_string())
}

/// `DefaultEngine.ini`: TotAdmin's server list refresh (`YuuIniClientFiles.DefaultEngine`). Lower-case `true`/`false`.
pub fn default_engine(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    document.get_or_add_section("/Game/Mods/TotAdmin/PreLoad/Tot_W_NoServer.Tot_W_NoServer_C")?.set_parameter(
        "NoServerListAutoRefresh",
        if settings.tot_admin_do_not_load_server_list { "true" } else { "false" },
    )
}

/// `GraniteBaking.ini`: texture baking quality `High` with ultra anisotropy, else `Medium` (`YuuIniClientFiles.Granite`).
pub fn granite(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    document
        .get_or_add_section("/script/granitematerialbaker.granitebakingsettings")?
        .set_parameter("Quality", if settings.ultra_anisotropy { "High" } else { "Medium" })
}

/// `DefaultGame.ini`: intro movies (`YuuIniClientFiles.SkipMovies`). Every `+StartupMovies` is removed; with the intro
/// kept the three movies are added again, otherwise `bWaitForMoviesToComplete` and `bMoviesAreSkippable` are `True`.
pub fn skip_movies(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let section = document.get_or_add_section("/Script/MoviePlayer.MoviePlayerSettings")?;
    section.remove_parameters("+StartupMovies");
    if !settings.remove_intro_video {
        for movie in ["StartupUE4", "StartupNvidia", "CinematicIntroV2"] {
            section.add_parameter("+StartupMovies", movie)?;
        }
    } else {
        section.set_parameter("bWaitForMoviesToComplete", "True")?;
        section.set_parameter("bMoviesAreSkippable", "True")?;
    }
    Ok(())
}

/// User `Engine.ini`: background sound, log filters and the physics scene (`YuuIniClientFiles.SoundSettings`).
///
/// * `[Audio] UnfocusedVolumeMultiplier` is `1.0` or the literal `0,0` (a comma: kept for parity with C#).
/// * `[Core.Log]` loses its parameters and gets one per filter (`Critical` written as `Fatal`, entries without a
///   level skipped); without filters the section goes, its comments too.
/// * `[/script/engine.physicssettings] bEnableAsyncScene`: the profile value in experiment mode, else the default.
pub fn sound_settings(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    document
        .get_or_add_section("Audio")?
        .set_parameter("UnfocusedVolumeMultiplier", if settings.background_sound { "1.0" } else { "0,0" })?;

    // Created (if missing) before the physics section, as in C#.
    document.get_or_add_section("Core.Log")?.clear_parameters();

    let enable_async_scene = if settings.experiment { settings.enable_async_scene } else { ENABLE_ASYNC_SCENE_DEFAULT };
    document
        .get_or_add_section("/script/engine.physicssettings")?
        .set_parameter("bEnableAsyncScene", bool_str(enable_async_scene))?;

    write_log_filters(document, &settings.log_filters)
}

/// User `Engine.ini`: `[SystemSettings] dw.MountModsInPlace=1` for Enhanced with the option on
/// (`YuuIniClientFiles.ModMounting`). Off removes only that entry (the other entries are the user's) and the section
/// once it has no parameter left; a missing section is not created.
pub fn mod_mounting(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let enabled = settings.edition.is_enhanced() && settings.mount_mods_in_place;
    if !enabled && !document.has_section(INI_SECTION_SYSTEM_SETTINGS) {
        return Ok(());
    }
    let section = document.get_or_add_section(INI_SECTION_SYSTEM_SETTINGS)?;
    if enabled {
        return section.set_parameter(CVAR_MOUNT_MODS_IN_PLACE, "1");
    }
    section.remove_parameters(CVAR_MOUNT_MODS_IN_PLACE);
    if section.parameter_count() == 0 {
        document.remove_section(INI_SECTION_SYSTEM_SETTINGS);
    }
    Ok(())
}

/// `DefaultScalability.ini`: `[TextureQuality@3] r.Streaming.PoolSize=1500+AddedTexturePool` and
/// `r.MaxAnisotropy=16|8` (`YuuIniClientFiles.UltraSetting`).
pub fn ultra_setting(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let section = document.get_or_add_section("TextureQuality@3")?;
    // C# int arithmetic is unchecked: it wraps.
    section.set_parameter("r.Streaming.PoolSize", 1500i32.wrapping_add(settings.added_texture_pool).to_string())?;
    section.set_parameter("r.MaxAnisotropy", if settings.ultra_anisotropy { "16" } else { "8" })
}

/// User `Game.ini`: `[/script/engine.player] ConfiguredInternetSpeed`, the profile value in experiment mode, else the
/// default 50000 (`YuuIniClientFiles.UserGameSetting`).
pub fn user_game_setting(settings: &ClientIniSettings, document: &mut IniDocument) -> Result<(), IniError> {
    let speed =
        if settings.experiment { settings.configured_internet_speed } else { CONFIGURED_INTERNET_SPEED_DEFAULT };
    document.get_or_add_section("/script/engine.player")?.set_parameter("ConfiguredInternetSpeed", speed.to_string())
}

/// Fills the (already cleared) first `[Core.Log]` from the filters, or removes it when there are none.
/// Shared by the client and the server writer.
pub(crate) fn write_log_filters(document: &mut IniDocument, filters: &[String]) -> Result<(), IniError> {
    if filters.is_empty() {
        document.remove_section("Core.Log");
        return Ok(());
    }
    let section = document.get_or_add_section("Core.Log")?;
    for filter in filters {
        if let Some((category, level)) = log_filters::split_filter(filter) {
            section.add_parameter(category, log_filters::normalize_verbosity(level))?;
        }
    }
    Ok(())
}

/// Reads and parses an INI file; a missing file is an empty document (`Tools.GetFileContent` + `IniParser.Parse`).
pub(crate) fn read_document(path: &Path) -> Result<IniDocument, IniError> {
    let text = read_ini_text(path)?;
    IniDocument::parse(&text).map_err(|e| IniError::Parse { path: path.to_path_buf(), source: Box::new(e) })
}

/// Joins a relative path in the Windows form of the C# constants (`ConanSandbox\Config\…`) component by component,
/// so it also works where `\` is no separator.
pub(crate) fn windows_relative(base: &Path, relative: &str) -> PathBuf {
    relative.split(['\\', '/']).filter(|part| !part.is_empty()).fold(base.to_path_buf(), |path, part| path.join(part))
}

/// A path of the client below `saved_folder` when it starts with `ConanSandbox\Saved\`, else below `client_folder`.
fn locate(client_folder: &Path, saved_folder: &Path, relative: &str) -> PathBuf {
    match strip_saved_prefix(relative) {
        Some(rest) => windows_relative(saved_folder, rest),
        None => windows_relative(client_folder, relative),
    }
}

/// The rest of `relative` after `ConanSandbox\Saved\` (any letter case), if it starts with it.
pub(crate) fn strip_saved_prefix(relative: &str) -> Option<&str> {
    let prefix_len = FOLDER_GAME_SAVE.len() + 1;
    let prefix = relative.get(..prefix_len)?.replace('/', "\\");
    prefix.eq_ignore_ascii_case(&format!("{FOLDER_GAME_SAVE}\\")).then(|| &relative[prefix_len..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn parse(text: &str) -> IniDocument {
        IniDocument::parse(text).expect("valid ini")
    }

    fn settings(edition: GameEdition) -> ClientIniSettings {
        ClientIniSettings { edition, ..ClientIniSettings::default() }
    }

    /// Program.cs: mounting the mods in place is the console variable in [SystemSettings], Enhanced only.
    #[test]
    fn mod_mounting_per_edition() {
        for edition in GameEdition::ALL {
            let enhanced = edition.is_enhanced();
            let off = settings(edition);
            let on = ClientIniSettings { mount_mods_in_place: true, ..settings(edition) };

            let mut engine = parse("[Audio]\nUnfocusedVolumeMultiplier=1.0\n");
            mod_mounting(&off, &mut engine).expect("edit");
            assert!(!engine.to_string().contains("SystemSettings"), "Without the option no section is added");
            mod_mounting(&on, &mut engine).expect("edit");
            mod_mounting(&on, &mut engine).expect("edit");
            let written = engine.to_string().replace(' ', "").replace('\r', "");
            assert_eq!(written.contains("[SystemSettings]\ndw.MountModsInPlace=1\n"), enhanced, "{edition}");
            assert_eq!(written.split("dw.MountModsInPlace").count(), if enhanced { 2 } else { 1 }, "{edition}");
            assert!(written.contains("[Audio]"));

            mod_mounting(&off, &mut engine).expect("edit");
            let text = engine.to_string();
            assert!(
                !text.contains("MountModsInPlace") && !text.contains("SystemSettings"),
                "Off removes entry and section"
            );

            let mut own = parse("[SystemSettings]\nr.Streaming.PoolSize=3000\ndw.MountModsInPlace=1\n");
            mod_mounting(&off, &mut own).expect("edit");
            let text = own.to_string();
            assert!(text.contains("r.Streaming.PoolSize") && !text.contains("MountModsInPlace"), "User entries stay");
        }
    }

    #[test]
    fn sound_settings_writes_audio_physics_and_log_filters() {
        let mut document = parse("[Core.Log]\n; keep me\nOld=Error\n[Audio]\nUnfocusedVolumeMultiplier=1.0\n");
        let profile = ClientIniSettings {
            log_filters: vec!["LogA=Critical".into(), "Broken".into(), " LogB = Error ".into()],
            ..ClientIniSettings::default()
        };
        sound_settings(&profile, &mut document).expect("edit");
        assert_eq!(
            document.to_string(),
            "[Core.Log]\n; keep me\nLogA = Fatal\nLogB = Error\n[Audio]\nUnfocusedVolumeMultiplier = 0,0\n\
             [/script/engine.physicssettings]\nbEnableAsyncScene = False\n"
        );

        let none =
            ClientIniSettings { log_filters: Vec::new(), background_sound: true, ..ClientIniSettings::default() };
        sound_settings(&none, &mut document).expect("edit");
        let text = document.to_string();
        assert!(!text.contains("Core.Log") && !text.contains("keep me"), "No filters: the section goes: {text}");
        assert!(text.contains("UnfocusedVolumeMultiplier = 1.0"));
    }

    #[test]
    fn new_engine_ini_gets_sections_in_csharp_order() {
        let mut document = IniDocument::new();
        sound_settings(&ClientIniSettings::default(), &mut document).expect("edit");
        let headers: Vec<_> = document.sections().iter().map(|s| s.name().to_string()).collect();
        assert_eq!(headers, ["", "Audio", "Core.Log", "/script/engine.physicssettings"]);
        assert_eq!(document.section("Core.Log").expect("log").parameter_count(), 39);
        assert!(document.to_string().contains("[Core.Log]\nLogSkinnedMeshComp = NoLogging\nNPC = Error\n"));
    }

    #[test]
    fn experimental_values_only_in_experiment_mode() {
        let profile = ClientIniSettings {
            enable_async_scene: true,
            configured_internet_speed: 100_000,
            ..ClientIniSettings::default()
        };
        let mut engine = IniDocument::new();
        let mut game = IniDocument::new();
        sound_settings(&profile, &mut engine).expect("edit");
        user_game_setting(&profile, &mut game).expect("edit");
        assert!(engine.to_string().contains("bEnableAsyncScene = False"));
        assert!(game.to_string().contains("[/script/engine.player]\nConfiguredInternetSpeed = 50000\n"));

        let experiment = ClientIniSettings { experiment: true, ..profile };
        sound_settings(&experiment, &mut engine).expect("edit");
        user_game_setting(&experiment, &mut game).expect("edit");
        assert!(engine.to_string().contains("bEnableAsyncScene = True"));
        assert!(game.to_string().contains("ConfiguredInternetSpeed = 100000"));
        assert_eq!(game.to_string().matches("ConfiguredInternetSpeed").count(), 1);
    }

    #[test]
    fn movies_texture_pool_granite_and_tot_admin() {
        let mut game =
            parse("[/Script/MoviePlayer.MoviePlayerSettings]\n+StartupMovies=Old\nbMoviesAreSkippable=False\n");
        skip_movies(&ClientIniSettings::default(), &mut game).expect("edit");
        assert_eq!(
            game.to_string(),
            "[/Script/MoviePlayer.MoviePlayerSettings]\nbMoviesAreSkippable = False\n+StartupMovies = StartupUE4\n\
             +StartupMovies = StartupNvidia\n+StartupMovies = CinematicIntroV2\n"
        );
        let skip = ClientIniSettings { remove_intro_video: true, ..ClientIniSettings::default() };
        skip_movies(&skip, &mut game).expect("edit");
        assert_eq!(
            game.to_string(),
            "[/Script/MoviePlayer.MoviePlayerSettings]\nbMoviesAreSkippable = True\nbWaitForMoviesToComplete = True\n"
        );

        let ultra =
            ClientIniSettings { ultra_anisotropy: true, added_texture_pool: 2000, ..ClientIniSettings::default() };
        let mut scalability = parse("[TextureQuality@3]\nr.Streaming.PoolSize=1000\nr.MaxAnisotropy=8\n");
        ultra_setting(&ultra, &mut scalability).expect("edit");
        assert_eq!(scalability.to_string(), "[TextureQuality@3]\nr.MaxAnisotropy = 16\nr.Streaming.PoolSize = 3500\n");

        let mut granite_ini = IniDocument::new();
        granite(&ultra, &mut granite_ini).expect("edit");
        granite(&ClientIniSettings::default(), &mut granite_ini).expect("edit");
        assert_eq!(granite_ini.to_string(), "[/script/granitematerialbaker.granitebakingsettings]\nQuality = Medium\n");

        let mut engine = IniDocument::new();
        let tot = ClientIniSettings { tot_admin_do_not_load_server_list: true, ..ClientIniSettings::default() };
        default_engine(&tot, &mut engine).expect("edit");
        assert_eq!(
            engine.to_string(),
            "[/Game/Mods/TotAdmin/PreLoad/Tot_W_NoServer.Tot_W_NoServer_C]\nNoServerListAutoRefresh = true\n"
        );
    }

    #[test]
    fn edits_target_the_files_of_the_attributes() {
        assert_eq!(
            ClientIniFile::DefaultEngine.relative_path(GameEdition::Enhanced),
            r"ConanSandbox\Config\DefaultEngine.ini"
        );
        assert_eq!(
            ClientIniFile::UserEngine.relative_path(GameEdition::Legacy),
            r"ConanSandbox\Saved\Config\WindowsNoEditor\Engine.ini"
        );
        assert_eq!(
            ClientIniFile::GraniteBaking.relative_path(GameEdition::EnhancedPtc),
            r"ConanSandbox\Saved\Config\Windows\GraniteBaking.ini"
        );
        assert!(ClientIniFile::UserGame.is_user_file() && !ClientIniFile::DefaultScalability.is_user_file());
        let engine_edits = CLIENT_EDITS.iter().filter(|(file, _)| *file == ClientIniFile::UserEngine).count();
        assert_eq!(engine_edits, 2);
    }

    #[test]
    fn paths_follow_edition_and_saved_folder() {
        let client = Path::new("client");
        let saved = Path::new("profiles").join("Main");
        let legacy = ClientIniPaths::new(client, &saved, GameEdition::Legacy);
        assert_eq!(legacy.default_engine, client.join("ConanSandbox").join("Config").join("DefaultEngine.ini"));
        assert_eq!(legacy.user_engine, saved.join("Config").join("WindowsNoEditor").join("Engine.ini"));
        assert_eq!(legacy.user_input, saved.join("Config").join("WindowsNoEditor").join("Input.ini"));
        let enhanced = ClientIniPaths::unresolved(client, GameEdition::Enhanced);
        let user = client.join("ConanSandbox").join("Saved").join("Config").join("Windows");
        assert_eq!(enhanced.user_game, user.join("Game.ini"));
        assert_eq!(enhanced.user_granite_baking, user.join("GraniteBaking.ini"));
        assert_eq!(
            enhanced.path(ClientIniFile::DefaultScalability),
            client.join(r"ConanSandbox/Config/DefaultScalability.ini")
        );
        assert_eq!(strip_saved_prefix(r"conansandbox/saved\Config\x.ini"), Some(r"Config\x.ini"));
        assert_eq!(strip_saved_prefix(r"ConanSandbox\Config\x.ini"), None);
    }

    /// Program.cs: the console hotkey per edition, through the whole launch write.
    #[test]
    fn console_hotkey_uses_the_edition_input_ini() {
        let root = tempfile::tempdir().expect("temp dir");
        for edition in GameEdition::ALL {
            let client = root.path().join(edition.to_string());
            let paths = ClientIniPaths::unresolved(&client, edition);
            let input = windows_relative(&client, &edition.file_ini_user().replace("{0}", "Input"));
            assert_eq!(paths.user_input, input);

            write_client_ini(&settings(edition), &paths).expect("write");
            assert!(!input.exists(), "Disabled option must not create Input.ini");

            let hotkey =
                ClientIniSettings { enable_console_on_hotkey: true, console_hotkey: "F10".into(), ..settings(edition) };
            write_client_ini(&hotkey, &paths).expect("write");
            let text = fs::read_to_string(&input).expect("input");
            assert!(text.split('\n').any(|line| line.trim() == "ConsoleKeys=F10"), "Use edition-specific Input.ini");

            let before = fs::read(&input).expect("bytes");
            write_client_ini(&settings(edition), &paths).expect("write");
            assert_eq!(fs::read(&input).expect("bytes"), before, "Disabling must preserve existing bindings");
        }
    }

    #[test]
    fn unsupported_hotkey_fails_the_launch_write() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = ClientIniPaths::unresolved(root.path(), GameEdition::Enhanced);
        let bad = ClientIniSettings {
            enable_console_on_hotkey: true,
            console_hotkey: "Q".into(),
            ..settings(GameEdition::Enhanced)
        };
        assert!(matches!(write_client_ini(&bad, &paths), Err(IniError::UnsupportedHotkey(_))));
        assert!(!paths.user_engine.exists());
    }

    #[test]
    fn launch_write_produces_every_file() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = ClientIniPaths::unresolved(root.path(), GameEdition::Enhanced);
        fs::create_dir_all(paths.user_engine.parent().expect("folder")).expect("folder");
        // CRLF, a BOM, an empty section and a duplicate: all normalised on write.
        let engine = "\u{FEFF}[Audio]\r\nUnfocusedVolumeMultiplier=1.0\r\n[]\r\nStray=1\r\n[Audio]\r\nOther=2\r\n";
        fs::write(&paths.user_engine, engine).expect("engine");
        let profile = ClientIniSettings {
            edition: GameEdition::Enhanced,
            mount_mods_in_place: true,
            log_filters: vec!["LogA=Error".into()],
            auto_connect: Some(ClientConnection { ip_address: "10.0.0.2".into(), port: 7777, password: "pw".into() }),
            ..ClientIniSettings::default()
        };
        write_client_ini(&profile, &paths).expect("write");

        let read = |path: &Path| fs::read_to_string(path).expect("written");
        assert_eq!(
            read(&paths.user_engine),
            "Stray = 1\n[Audio]\nUnfocusedVolumeMultiplier = 0,0\nOther = 2\n[Core.Log]\nLogA = Error\n\
             [/script/engine.physicssettings]\nbEnableAsyncScene = False\n[SystemSettings]\ndw.MountModsInPlace = 1\n"
        );
        assert_eq!(
            read(&paths.default_engine),
            "[/Game/Mods/TotAdmin/PreLoad/Tot_W_NoServer.Tot_W_NoServer_C]\nNoServerListAutoRefresh = false\n"
        );
        assert_eq!(
            read(&paths.user_granite_baking),
            "[/script/granitematerialbaker.granitebakingsettings]\nQuality = Medium\n"
        );
        assert!(read(&paths.default_game).contains("+StartupMovies = CinematicIntroV2"));
        assert_eq!(
            read(&paths.default_scalability),
            "[TextureQuality@3]\nr.MaxAnisotropy = 8\nr.Streaming.PoolSize = 1500\n"
        );
        assert_eq!(
            read(&paths.user_game),
            "[/script/engine.player]\nConfiguredInternetSpeed = 50000\n[SavedServers]\nLastPassword = pw\n\
             LastConnected = 10.0.0.2:7777\n[SavedCoopData]\nStartedListenServerSession = False\n"
        );
        assert!(!paths.user_input.exists());
    }

    #[test]
    fn invalid_file_stops_before_any_write() {
        let root = tempfile::tempdir().expect("temp dir");
        let paths = ClientIniPaths::unresolved(root.path(), GameEdition::Legacy);
        fs::create_dir_all(paths.user_game.parent().expect("folder")).expect("folder");
        fs::write(&paths.user_game, "[A]\nnot a line\n").expect("game");
        match write_client_ini(&ClientIniSettings::default(), &paths) {
            Err(IniError::Parse { path, source }) => {
                assert_eq!(path, paths.user_game);
                assert!(matches!(*source, IniError::InvalidLine { line_number: 2, .. }));
            }
            other => panic!("expected a parse error: {other:?}"),
        }
        assert!(!paths.default_engine.exists() && !paths.user_engine.exists());
    }

    #[test]
    fn last_connection_replaces_earlier_values() {
        let root = tempfile::tempdir().expect("temp dir");
        let game = root.path().join("Game.ini");
        fs::write(&game, "[SavedServers]\nLastConnected=1.1.1.1:1\nLastPassword=old\nFavorite=x\n").expect("game");
        let connection = ClientConnection { ip_address: "127.0.0.1".into(), port: 7779, password: String::new() };
        write_last_connection(&game, &connection).expect("write");
        assert_eq!(
            fs::read_to_string(&game).expect("read"),
            "[SavedServers]\nLastPassword =\nLastConnected = 127.0.0.1:7779\nFavorite = x\n\
             [SavedCoopData]\nStartedListenServerSession = False\n"
        );
    }
}
