//! Where the data of each edition lies, what is there, and which C# version is installed.

use crate::Result;
use std::fs;
use std::path::{Path, PathBuf};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    COMPANY_FOLDER, FOLDER_BACKUP, FOLDER_CLIENT_PROFILES, FOLDER_MODLIST_PROFILES, FOLDER_SERVER_PROFILES,
    FOLDER_SYNC_PROFILES, PRODUCT_FOLDER,
};

/// The folders Trebuchet uses on a PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    /// `%APPDATA%\totchinuko\trebuchet`: settings, UI settings, Discord bot settings and secrets, logs.
    pub app_config: PathBuf,
    /// `Documents\totchinuko\trebuchet`: the default directory of saves and profiles (`GetDataDirectoryDefault`).
    pub default_profiles: PathBuf,
}

impl Locations {
    /// The folders of the current Windows user.
    pub fn of_this_pc() -> Option<Self> {
        let base = directories::BaseDirs::new()?;
        // Windows always has Documents; elsewhere it may be unset (no XDG user dirs), then ~/Documents.
        let documents = directories::UserDirs::new()
            .and_then(|u| u.document_dir().map(Path::to_path_buf))
            .unwrap_or_else(|| base.home_dir().join("Documents"));
        Some(Self {
            app_config: base.config_dir().join(COMPANY_FOLDER).join(PRODUCT_FOLDER),
            default_profiles: documents.join(COMPANY_FOLDER).join(PRODUCT_FOLDER),
        })
    }

    /// `settings.live.json`, `settings.enhanced.json`, `settings.enhanced.ptc.json`.
    pub fn settings_file(&self, edition: GameEdition) -> PathBuf {
        self.app_config.join(edition.config_file_name())
    }

    /// `settings.ui.json` (Legacy, also the shared start window file), `settings.ui.enhanced.json`,
    /// `settings.ui.enhanced.ptc.json` (`AppConstants.GetUIConfigPath`).
    pub fn ui_settings_file(&self, edition: GameEdition) -> PathBuf {
        self.app_config.join(ui_settings_name(edition))
    }

    /// `discord-bot.<legacy|enhanced|enhancedptc>.json` (`DiscordBotConfig.GetPath`).
    pub fn bot_settings_file(&self, edition: GameEdition) -> PathBuf {
        self.app_config.join(format!("{}.json", bot_base_name(edition)))
    }

    /// The protected token, webhooks and the bot's small stores (`BotWebhook` file names).
    pub fn bot_secret_files(&self, edition: GameEdition) -> Vec<PathBuf> {
        BOT_SECRET_EXTENSIONS
            .iter()
            .map(|ext| self.app_config.join(format!("{}{ext}", bot_base_name(edition))))
            .collect()
    }

    /// The root of saves and profiles of an edition: `Config.ProfileDirectory` of its settings, or the default
    /// (`AppSetup.GetDataDirectory`). The edition folder (`Live`, `Enhanced`, `EnhancedPTC`) is below it.
    pub fn profile_root(&self, edition: GameEdition) -> PathBuf {
        read_profile_directory(&self.settings_file(edition)).unwrap_or_else(|| self.default_profiles.clone())
    }

    /// `<root>\<Live|Enhanced|EnhancedPTC>`.
    pub fn edition_folder(&self, edition: GameEdition) -> PathBuf {
        self.profile_root(edition).join(edition.version_folder())
    }

    /// Backups of the server saves: Legacy at `<root>\Backups`, the other editions at `<root>\<Version>\Backups`.
    pub fn backup_folder(&self, edition: GameEdition) -> PathBuf {
        match edition {
            GameEdition::Legacy => self.profile_root(edition).join(FOLDER_BACKUP),
            _ => self.edition_folder(edition).join(FOLDER_BACKUP),
        }
    }
}

/// Extensions of the bot files next to `discord-bot.<edition>.json`: the DPAPI-protected token and webhooks, and
/// the stores of the mod update log and the bot identity.
pub(crate) const BOT_SECRET_EXTENSIONS: [&str; 6] =
    [".token", ".audit-webhook", ".community-webhook", ".modupdates-webhook", ".mod-versions", ".identity"];

pub(crate) fn ui_settings_name(edition: GameEdition) -> &'static str {
    match edition {
        GameEdition::Legacy => "settings.ui.json",
        GameEdition::Enhanced => "settings.ui.enhanced.json",
        GameEdition::EnhancedPtc => "settings.ui.enhanced.ptc.json",
    }
}

pub(crate) fn bot_base_name(edition: GameEdition) -> &'static str {
    match edition {
        GameEdition::Legacy => "discord-bot.legacy",
        GameEdition::Enhanced => "discord-bot.enhanced",
        GameEdition::EnhancedPtc => "discord-bot.enhancedptc",
    }
}

/// `ProfileDirectory` of a settings file, when it is set.
fn read_profile_directory(settings: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(settings).ok()?;
    let json: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let dir = json.get("ProfileDirectory")?.as_str()?.trim();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

/// What one edition has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditionInventory {
    pub edition: GameEdition,
    pub settings: bool,
    pub ui_settings: bool,
    pub bot_settings: bool,
    pub bot_secrets: usize,
    pub client_profiles: Vec<String>,
    pub server_profiles: Vec<String>,
    pub mod_lists: Vec<String>,
    pub sync_lists: Vec<String>,
    /// Root of the saves and profiles of this edition.
    pub profile_root: PathBuf,
}

impl EditionInventory {
    pub fn is_empty(&self) -> bool {
        !self.settings
            && !self.ui_settings
            && !self.bot_settings
            && self.client_profiles.is_empty()
            && self.server_profiles.is_empty()
            && self.mod_lists.is_empty()
            && self.sync_lists.is_empty()
    }
}

/// What is there on this PC, per edition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventory {
    pub editions: Vec<EditionInventory>,
}

impl Inventory {
    pub fn is_empty(&self) -> bool {
        self.editions.iter().all(EditionInventory::is_empty)
    }

    pub fn client_profiles(&self) -> usize {
        self.editions.iter().map(|e| e.client_profiles.len()).sum()
    }

    pub fn server_profiles(&self) -> usize {
        self.editions.iter().map(|e| e.server_profiles.len()).sum()
    }

    pub fn mod_lists(&self) -> usize {
        self.editions.iter().map(|e| e.mod_lists.len() + e.sync_lists.len()).sum()
    }
}

/// Looks at the settings and profile folders of every edition.
pub fn inventory(locations: &Locations) -> Result<Inventory> {
    let mut editions = Vec::new();
    for edition in GameEdition::ALL {
        let folder = locations.edition_folder(edition);
        editions.push(EditionInventory {
            edition,
            settings: locations.settings_file(edition).is_file(),
            ui_settings: locations.ui_settings_file(edition).is_file(),
            bot_settings: locations.bot_settings_file(edition).is_file(),
            bot_secrets: locations.bot_secret_files(edition).iter().filter(|p| p.is_file()).count(),
            client_profiles: subfolders(&folder.join(FOLDER_CLIENT_PROFILES)),
            server_profiles: subfolders(&folder.join(FOLDER_SERVER_PROFILES)),
            mod_lists: json_files(&folder.join(FOLDER_MODLIST_PROFILES)),
            sync_lists: json_files(&folder.join(FOLDER_SYNC_PROFILES)),
            profile_root: locations.profile_root(edition),
        });
    }
    Ok(Inventory { editions })
}

/// Profile folders (a folder is a profile; hidden staging folders `.trebuchet-copy-*` are not).
pub(crate) fn subfolders(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Single-file profiles (`<name>.json`, without `.bak`/`.tmp`).
pub(crate) fn json_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter_map(|n| n.strip_suffix(".json").map(str::to_owned))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// The installed Trebuchet according to its uninstall entry (same AppId for the C# and the Rust setup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    pub location: PathBuf,
    /// The folder still has the .NET files of the C# version.
    pub is_csharp: bool,
}

/// The uninstall entry of `{969822EF-2BED-42AA-8BD2-232206B94EEC}` (per user or for all users).
#[cfg(windows)]
pub fn installed_version() -> Option<Installed> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{969822EF-2BED-42AA-8BD2-232206B94EEC}_is1";
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(key) = RegKey::predef(hive).open_subkey(KEY) {
            let version: String = key.get_value("DisplayVersion").unwrap_or_default();
            let location: String = key.get_value("InstallLocation").unwrap_or_default();
            let location = PathBuf::from(location);
            let is_csharp = location.join("Trebuchet.dll").is_file() || location.join("TrebuchetLib.dll").is_file();
            return Some(Installed { version, location, is_csharp });
        }
    }
    None
}

/// Only Windows has the uninstall entry.
#[cfg(not(windows))]
pub fn installed_version() -> Option<Installed> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn locations(root: &Path) -> Locations {
        Locations { app_config: root.join("appdata"), default_profiles: root.join("documents") }
    }

    #[test]
    fn file_names_match_the_original() {
        let l = locations(Path::new("/x"));
        assert!(l.settings_file(GameEdition::EnhancedPtc).ends_with("settings.enhanced.ptc.json"));
        assert!(l.ui_settings_file(GameEdition::Legacy).ends_with("settings.ui.json"));
        assert!(l.bot_settings_file(GameEdition::EnhancedPtc).ends_with("discord-bot.enhancedptc.json"));
        assert!(l.bot_secret_files(GameEdition::Enhanced)[0].ends_with("discord-bot.enhanced.token"));
        assert!(l.edition_folder(GameEdition::Legacy).ends_with("documents/Live"));
        assert!(l.backup_folder(GameEdition::Legacy).ends_with("documents/Backups"));
        assert!(l.backup_folder(GameEdition::Enhanced).ends_with("documents/Enhanced/Backups"));
    }

    #[test]
    fn profile_directory_of_the_settings_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let l = locations(dir.path());
        fs::create_dir_all(&l.app_config).unwrap();
        let custom = dir.path().join("D-Trebuchet");
        let json = serde_json::json!({ "ProfileDirectory": custom.display().to_string() });
        fs::write(l.settings_file(GameEdition::Enhanced), json.to_string()).unwrap();
        assert_eq!(l.profile_root(GameEdition::Enhanced), custom);
        assert_eq!(l.profile_root(GameEdition::Legacy), l.default_profiles);
    }

    #[test]
    fn inventory_counts_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let l = locations(dir.path());
        let ed = l.edition_folder(GameEdition::Enhanced);
        fs::create_dir_all(ed.join("ClientProfiles/Main")).unwrap();
        fs::create_dir_all(ed.join("ClientProfiles/.trebuchet-copy-1")).unwrap();
        fs::create_dir_all(ed.join("ServerProfiles/PvE")).unwrap();
        fs::create_dir_all(ed.join("Modlists")).unwrap();
        fs::write(ed.join("Modlists/List.json"), "{}").unwrap();
        fs::write(ed.join("Modlists/List.json.bak"), "{}").unwrap();
        let inv = inventory(&l).unwrap();
        let e = inv.editions.iter().find(|e| e.edition == GameEdition::Enhanced).unwrap();
        assert_eq!(e.client_profiles, ["Main"]);
        assert_eq!(e.server_profiles, ["PvE"]);
        assert_eq!(e.mod_lists, ["List"]);
        assert!(!inv.is_empty());
    }
}
