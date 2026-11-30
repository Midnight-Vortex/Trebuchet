//! Folder layout of Trebuchet (port of the paths of `TrebuchetLib/Services/AppSetup.cs`, `AppClientFiles.cs`,
//! `AppServerFiles.cs`, `AppModlistFiles.cs`, `AppSyncFiles.cs` and `BackupManager.GetBackupDirectory`).
//!
//! | Root | Default | Contents |
//! |---|---|---|
//! | settings | `%AppData%\totchinuko\trebuchet` | `settings.*.json`, `settings.ui*.json`, `crash-restarts.json`, `logs` |
//! | profiles (`Config.ProfileDirectory`) | `Documents\totchinuko\trebuchet` | `<edition>\{ClientProfiles, ServerProfiles, Modlists, Sync, Backups}`; Legacy backups in `Backups` at the root |
//! | data (`Config.DataDirectory`) | `%ProgramData%\totchinuko\trebuchet` | `<edition>\ServerInstances`, `Workshop`, `GameSaved`, `EmptyGame` |

use super::refs::ProfileKind;
use crate::config::Config;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    COMPANY_FOLDER, FILE_SERVER_BIN, FILE_SERVER_PROXY_BIN, FILE_START_DATE_JSON, FOLDER_BACKUP, FOLDER_GAME_BINARIES,
    FOLDER_INSTANCE_PATTERN, FOLDER_SERVER_INSTANCES, FOLDER_WORKSHOP, GAME_EMPTY_JUNCTION, GAME_PRIMARY_JUNCTION,
    PRODUCT_FOLDER,
};

/// Default root of the saves, mod lists and sync lists: `Documents\totchinuko\trebuchet`
/// (`AppSetup.GetDataDirectoryDefault`). Without a Documents folder the path is relative, as in C#.
pub fn default_profile_root() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(COMPANY_FOLDER)
        .join(PRODUCT_FOLDER)
}

/// Default directory of downloaded data: `%ProgramData%\totchinuko\trebuchet`
/// (`AppSetup.GetCommonAppDataDirectoryDefault`).
pub fn default_data_root() -> PathBuf {
    trebuchet_core::paths::default_data_dir().unwrap_or_else(|| PathBuf::from(COMPANY_FOLDER).join(PRODUCT_FOLDER))
}

/// Folder of the settings: `%AppData%\totchinuko\trebuchet` (`AppSetup.GetAppConfigDirectory`).
pub fn app_config_dir() -> PathBuf {
    trebuchet_core::paths::app_config_dir().unwrap_or_else(|| PathBuf::from(COMPANY_FOLDER).join(PRODUCT_FOLDER))
}

/// Path of the settings of an edition (`Constants.GetConfigPath`, without creating the folder).
pub fn config_path(config_dir: &Path, edition: GameEdition) -> PathBuf {
    config_dir.join(edition.config_file_name())
}

/// Port of `tot_lib.Utils.IsDirectoryWritable`: a probe file can be created (and is removed again).
pub fn is_directory_writable(path: &Path) -> bool {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let probe = path.join(format!("trebuchet-probe-{}-{nanos:x}.tmp", std::process::id()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Port of `AppFiles.IsDirectoryValidForData`: the data directory chosen in the settings must be set, exist and be
/// writable.
pub fn is_directory_valid_for_data(path: &str) -> bool {
    !path.is_empty() && Path::new(path).is_dir() && is_directory_writable(Path::new(path))
}

/// The folders of one edition (port of the path functions of `AppSetup`).
#[derive(Debug)]
pub struct AppPaths {
    edition: GameEdition,
    profile_directory: String,
    default_profile_root: PathBuf,
    data_directory: String,
    default_data_root: PathBuf,
    validated_data_directory: Mutex<Option<String>>,
}

impl AppPaths {
    /// Paths with explicit roots: `profile_directory` and `data_directory` are the values of the settings (empty:
    /// the defaults given here).
    pub fn new(
        edition: GameEdition,
        profile_directory: &str,
        data_directory: &str,
        default_profile_root: PathBuf,
        default_data_root: PathBuf,
    ) -> Self {
        AppPaths {
            edition,
            profile_directory: profile_directory.to_string(),
            default_profile_root,
            data_directory: data_directory.to_string(),
            default_data_root,
            validated_data_directory: Mutex::new(None),
        }
    }

    /// Paths of the settings with the standard folders of the system.
    pub fn from_config(config: &Config, edition: GameEdition) -> Self {
        Self::new(
            edition,
            &config.profile_directory,
            &config.data_directory,
            default_profile_root(),
            default_data_root(),
        )
    }

    /// The edition.
    pub fn edition(&self) -> GameEdition {
        self.edition
    }

    /// `AppSetup.VersionFolder`: Live, Enhanced or EnhancedPTC.
    pub fn version_folder(&self) -> &'static str {
        self.edition.version_folder()
    }

    /// Port of `AppSetup.GetDataDirectory`: root of saves, mod lists, sync lists and backups: `Config.ProfileDirectory`,
    /// or Documents when it is empty or white space. There is no fallback when the chosen directory is missing (see
    /// [`AppPaths::is_profile_root_available`]).
    pub fn profile_root(&self) -> PathBuf {
        if self.profile_directory.trim().is_empty() {
            self.default_profile_root.clone()
        } else {
            PathBuf::from(&self.profile_directory)
        }
    }

    /// Port of `AppSetup.IsDataDirectoryAvailable`: false when the settings name a profile directory whose edition
    /// folder is missing (drive not connected, folder deleted): Trebuchet must not start and create empty saves.
    pub fn is_profile_root_available(&self) -> bool {
        self.profile_directory.trim().is_empty()
            || Path::new(&self.profile_directory).join(self.version_folder()).is_dir()
    }

    /// Port of `AppSetup.GetCommonAppDataDirectory`: the data directory of the settings when it is valid
    /// ([`is_directory_valid_for_data`]), else the default. A valid value is checked only once (one failing probe
    /// switched to ProgramData, where the instances looked missing); an invalid one is checked again next time.
    pub fn data_root(&self) -> PathBuf {
        let custom = &self.data_directory;
        let mut validated = self.validated_data_directory.lock().unwrap_or_else(|e| e.into_inner());
        if !custom.is_empty() && validated.as_deref() == Some(custom.as_str()) {
            return PathBuf::from(custom);
        }
        if is_directory_valid_for_data(custom) {
            *validated = Some(custom.clone());
            return PathBuf::from(custom);
        }
        self.default_data_root.clone()
    }

    /// The folder of the profiles of a kind (`GetBaseFolder` of the file handlers):
    /// `<profile root>/<edition>/{ClientProfiles, ServerProfiles, Modlists, Sync}`.
    pub fn profile_folder(&self, kind: ProfileKind) -> PathBuf {
        self.profile_root().join(self.version_folder()).join(kind.folder_name())
    }

    /// Port of `BackupManager.GetBackupDirectory` without creating it: `<profile root>/Backups` for Legacy,
    /// `<profile root>/<edition>/Backups` for Enhanced and Enhanced PTC.
    pub fn backup_directory(&self) -> PathBuf {
        let root = self.profile_root();
        let base = if self.edition.is_enhanced() { root.join(self.version_folder()) } else { root };
        base.join(FOLDER_BACKUP)
    }

    /// Port of `AppSetup.GetServerInstancePath`/`GetBaseInstancePath()`: `<data>/<edition>/ServerInstances`.
    pub fn server_instance_path(&self) -> PathBuf {
        self.base_instance_path(self.edition)
    }

    /// Port of `AppSetup.GetBaseInstancePath(edition)`.
    pub fn base_instance_path(&self, edition: GameEdition) -> PathBuf {
        self.data_root().join(edition.version_folder()).join(FOLDER_SERVER_INSTANCES)
    }

    /// Port of `AppSetup.GetInstancePath`: `<data>/<edition>/ServerInstances/Instance_<n>`.
    pub fn instance_path(&self, instance: usize) -> PathBuf {
        self.server_instance_path().join(FOLDER_INSTANCE_PATTERN.replace("{0}", &instance.to_string()))
    }

    /// Port of `AppSetup.GetIntanceBinary`: the `ConanSandboxServer.exe` of an instance.
    pub fn instance_binary(&self, instance: usize) -> PathBuf {
        self.instance_path(instance).join(FILE_SERVER_PROXY_BIN)
    }

    /// Port of `AppSetup.GetInstanceInternalBinary`: `ConanSandbox\Binaries\Win64\ConanSandboxServer-Win64-Shipping.exe`
    /// of an instance.
    pub fn instance_internal_binary(&self, instance: usize) -> PathBuf {
        self.instance_path(instance).join(FOLDER_GAME_BINARIES).join(FILE_SERVER_BIN)
    }

    /// `start-dates.json` of the instances of this edition (`Launcher.LoadStartDates`).
    pub fn start_dates_path(&self) -> PathBuf {
        self.server_instance_path().join(FILE_START_DATE_JSON)
    }

    /// Port of `AppSetup.GetWorkshopFolder`: `<data>/Workshop`, shared by the editions.
    pub fn workshop_folder(&self) -> PathBuf {
        self.data_root().join(FOLDER_WORKSHOP)
    }

    /// Port of `AppSetup.GetPrimaryJunction`: `<data>/GameSaved`.
    pub fn primary_junction(&self) -> PathBuf {
        self.data_root().join(GAME_PRIMARY_JUNCTION)
    }

    /// Port of `AppSetup.GetEmptyJunction`: `<data>/EmptyGame`.
    pub fn empty_junction(&self) -> PathBuf {
        self.data_root().join(GAME_EMPTY_JUNCTION)
    }

    /// Port of `AppSetup.TryGetInstanceIndexFromPath`: the instance (below `instance_count`) whose internal server
    /// binary is `path` (full paths compared, without case on Windows). `None` for an empty path (a process that is
    /// exiting has no command line).
    pub fn instance_index_from_path(&self, path: &str, instance_count: usize) -> Option<usize> {
        if path.trim().is_empty() {
            return None;
        }
        let full = std::path::absolute(path).ok()?;
        (0..instance_count).find(|&i| {
            std::path::absolute(self.instance_internal_binary(i)).is_ok_and(|candidate| same_path(&candidate, &full))
        })
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) { crate::text::eq_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()) } else { a == b }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(edition: GameEdition, profile: &str, data: &str) -> AppPaths {
        AppPaths::new(edition, profile, data, PathBuf::from("docs"), PathBuf::from("programdata"))
    }

    #[test]
    fn layout_per_edition() {
        let legacy = paths(GameEdition::Legacy, "", "");
        assert_eq!(legacy.profile_folder(ProfileKind::Client), Path::new("docs").join("Live").join("ClientProfiles"));
        assert_eq!(legacy.profile_folder(ProfileKind::ModList), Path::new("docs").join("Live").join("Modlists"));
        assert_eq!(legacy.backup_directory(), Path::new("docs").join("Backups"));
        assert_eq!(legacy.server_instance_path(), Path::new("programdata").join("Live").join("ServerInstances"));
        assert_eq!(
            legacy.instance_path(2),
            Path::new("programdata").join("Live").join("ServerInstances").join("Instance_2")
        );
        assert_eq!(legacy.workshop_folder(), Path::new("programdata").join("Workshop"));
        assert_eq!(legacy.start_dates_path(), legacy.server_instance_path().join("start-dates.json"));

        let ptc = paths(GameEdition::EnhancedPtc, " ", "");
        assert_eq!(ptc.profile_folder(ProfileKind::Sync), Path::new("docs").join("EnhancedPTC").join("Sync"));
        assert_eq!(ptc.backup_directory(), Path::new("docs").join("EnhancedPTC").join("Backups"));
        assert_eq!(ptc.primary_junction(), Path::new("programdata").join("GameSaved"));
        assert_eq!(ptc.instance_binary(0).file_name().unwrap(), "ConanSandboxServer.exe");
        assert_eq!(
            config_path(Path::new("cfg"), GameEdition::Enhanced),
            Path::new("cfg").join("settings.enhanced.json")
        );
    }

    #[test]
    fn profile_and_data_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let custom = paths(GameEdition::Enhanced, &root, &root);
        assert_eq!(custom.profile_root(), dir.path());
        assert!(!custom.is_profile_root_available(), "the edition folder is missing");
        std::fs::create_dir(dir.path().join("Enhanced")).unwrap();
        assert!(custom.is_profile_root_available());
        assert!(paths(GameEdition::Enhanced, "", "").is_profile_root_available());

        assert_eq!(custom.data_root(), dir.path());
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        assert_eq!(paths(GameEdition::Legacy, "", &missing).data_root(), Path::new("programdata"));
        assert!(!is_directory_valid_for_data(""));
        assert!(!is_directory_valid_for_data(&missing));
        assert!(is_directory_valid_for_data(&root));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "the probe file is removed");
    }

    #[test]
    fn instance_from_binary_path() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_string_lossy().into_owned();
        let paths = paths(GameEdition::Legacy, "", &data);
        let binary = paths.instance_internal_binary(1).to_string_lossy().into_owned();
        assert_eq!(paths.instance_index_from_path(&binary, 3), Some(1));
        assert_eq!(paths.instance_index_from_path(&binary, 1), None);
        assert_eq!(paths.instance_index_from_path("  ", 3), None);
    }
}
