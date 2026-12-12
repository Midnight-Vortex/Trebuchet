//! Constants of `TrebuchetLib/Constants.cs` (only the ones the port uses so far; extend as needed).

/// Steam app ID of the Conan Exiles client (Legacy and Enhanced).
pub const APP_ID_LIVE_CLIENT: u32 = 440_900;
/// Steam app ID of the Conan Exiles dedicated server (shared by Legacy and Enhanced).
pub const APP_ID_LIVE_SERVER: u32 = 443_030;
/// Steam app ID of the Conan Exiles public test client.
pub const APP_ID_PTC_CLIENT: u32 = 931_180;
/// Steam app ID of the Conan Exiles public test server.
pub const APP_ID_PTC_SERVER: u32 = 931_580;

/// Client apps whose workshop items Trebuchet downloads (`Steam.UpdateMods`).
pub const WORKSHOP_CLIENT_APPS: [u32; 2] = [APP_ID_LIVE_CLIENT, APP_ID_PTC_CLIENT];

pub const FILE_CLIENT_BIN: &str = "ConanSandbox.exe";
pub const FILE_CLIENT_BE_BIN: &str = "ConanSandbox_BE.exe";
pub const FILE_CLIENT_ENHANCED_BIN: &str = "ConanSandbox-Win64-Shipping.exe";
/// The crash window the game opens when it crashes (`Engine\Binaries\Win64` of the install); it outlives the game.
pub const FILE_CRASH_REPORTER_BIN: &str = "CrashReportClient.exe";
pub const FILE_SERVER_BIN: &str = "ConanSandboxServer-Win64-Shipping.exe";
pub const FILE_SERVER_PROXY_BIN: &str = "ConanSandboxServer.exe";
pub const FILE_GAME_LOG: &str = "ConanSandbox.log";
pub const FILE_BUILD_ID: &str = "buildid";
pub const FILE_GENERATED_MODLIST: &str = "modlist.txt";
pub const FILE_PROFILE_CONFIG: &str = "profile.json";
pub const FILE_MAP_JSON: &str = "maps.json";
pub const FILE_START_DATE_JSON: &str = "start-dates.json";
pub const FILE_REQUIRES_RESTART: &str = "RequiresRestart.txt";

pub const FILE_LIVE_CONFIG: &str = "settings.live.json";
pub const FILE_ENHANCED_CONFIG: &str = "settings.enhanced.json";
pub const FILE_ENHANCED_PTC_CONFIG: &str = "settings.enhanced.ptc.json";

pub const FILE_INI_BASE: &str = r"Engine\Config\Base{0}.ini";
pub const FILE_INI_DEFAULT: &str = r"ConanSandbox\Config\Default{0}.ini";
pub const FILE_INI_SERVER: &str = r"ConanSandbox\Saved\Config\WindowsServer\{0}.ini";
pub const FILE_INI_USER: &str = r"ConanSandbox\Saved\Config\WindowsNoEditor\{0}.ini";
pub const FILE_INI_USER_ENHANCED: &str = r"ConanSandbox\Saved\Config\Windows\{0}.ini";

pub const FOLDER_CLIENT_PROFILES: &str = "ClientProfiles";
pub const FOLDER_GAME_BINARIES: &str = r"ConanSandbox\Binaries\Win64";
pub const FOLDER_GAME_SAVE: &str = r"ConanSandbox\Saved";
pub const FOLDER_GAME_SAVE_LOG: &str = "Logs";
pub const FOLDER_INSTANCE_PATTERN: &str = "Instance_{0}";
pub const FOLDER_LIVE: &str = "Live";
pub const FOLDER_ENHANCED: &str = "Enhanced";
pub const FOLDER_ENHANCED_PTC: &str = "EnhancedPTC";
pub const FOLDER_EXTRACTED_MODS: &str = "ExtractedMods";
pub const FOLDER_MODLIST_PROFILES: &str = "Modlists";
pub const FOLDER_SYNC_PROFILES: &str = "Sync";
pub const FOLDER_SERVER_INSTANCES: &str = "ServerInstances";
pub const FOLDER_SERVER_PROFILES: &str = "ServerProfiles";
pub const FOLDER_WORKSHOP: &str = "Workshop";
pub const FOLDER_BACKUP: &str = "Backups";
pub const LOG_FOLDER: &str = "logs";

/// Folder names of the example server save Trebuchet creates once (one per UI language).
pub const EXAMPLE_SERVER_PROFILE_NAMES: [&str; 2] = ["Example-All-Options", "Beispiel-Alle-Optionen"];

pub const GAME_ARGS_LOG: &str = "-log";
pub const GAME_ARGS_EXT: &str = "-xls=ext";
pub const GAME_ARGS_MOD_LIST: &str = "-modlist=\"{0}\"";
/// One hyphen, unlike the `--continuesession` of the original: Unreal Engine 5 (Enhanced) only takes a switch with a
/// space before its hyphen, so the game stayed in the main menu instead of joining. Unreal Engine 4 (Legacy) takes
/// either.
pub const GAME_ARGS_CONTINUE_SESSION: &str = "-continuesession";
pub const GAME_ARGS_USE_ALL_CORES: &str = "-useallavailablecores";

pub const INI_SECTION_SYSTEM_SETTINGS: &str = "SystemSettings";
pub const CVAR_MOUNT_MODS_IN_PLACE: &str = "dw.MountModsInPlace";
pub const REGEX_SAVED_FOLDER: &str = r"ConanSandbox([\\/]+)Saved";

pub const SERVER_ARGS_MAX_PLAYERS: &str = "-MaxPlayers={0}";
pub const SERVER_ARGS_MULTI_HOME: &str = "-MULTIHOME={0}";
pub const SERVER_ARGS_MULTI_HOME_HTTP: &str = "-MULTIHOMEHTTP={0}";

pub const STEAM_WORKSHOP_URL: &str = "https://steamcommunity.com/sharedfiles/filedetails/?id={0}";
pub const GAME_PRIMARY_JUNCTION: &str = "GameSaved";
pub const GAME_EMPTY_JUNCTION: &str = "EmptyGame";

pub const BOULDER_EXE: &str = "boulder.exe";
pub const STEAM_CLIENT_EXE: &str = "steam.exe";

pub const ARG_LIVE: &str = "--live";
pub const ARG_ENHANCED: &str = "--enhanced";
pub const ARG_PTC: &str = "--ptc";
pub const ARG_CATAPULT: &str = "--catapult";
pub const ARG_EXPERIMENT: &str = "--experiment";

pub const URI_SCHEME: &str = "trebuchet";
pub const URI_SYNC_HOST: &str = "sync";
pub const URI_MOD_LIST_HOST: &str = "mods";
pub const URI_CLIENT_HOST: &str = "clients";
pub const URI_SERVER_HOST: &str = "servers";

/// Company and product of the C# assemblies: they name the folders under
/// `%AppData%` (settings) and `%ProgramData%` (downloaded data), e.g. `%ProgramData%\totchinuko\trebuchet`.
pub const COMPANY_FOLDER: &str = "totchinuko";
pub const PRODUCT_FOLDER: &str = "trebuchet";
