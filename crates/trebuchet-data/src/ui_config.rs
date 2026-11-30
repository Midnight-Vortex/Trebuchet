//! Settings of the user interface, `settings.ui[.enhanced][.ptc].json` (port of `Trebuchet/UIConfig.cs` and the UI
//! settings parts of `Trebuchet/App.axaml.cs` and `Utils/AppConstants.cs`).

use crate::json::{JsonFileError, load_file, null_as_default, null_items_as_default, save_file};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use trebuchet_core::GameEdition;

/// UI settings file of Legacy (`AppConstants.ConfigFileName`); also the shared one before an edition is chosen.
pub const FILE_UI_CONFIG: &str = "settings.ui.json";
/// UI settings file of Enhanced (`AppConstants.ConfigFileNameEnhanced`).
pub const FILE_UI_CONFIG_ENHANCED: &str = "settings.ui.enhanced.json";
/// UI settings file of Enhanced PTC (`AppConstants.ConfigFileNameEnhancedPtc`).
pub const FILE_UI_CONFIG_ENHANCED_PTC: &str = "settings.ui.enhanced.ptc.json";
/// Languages of the user interface (`AppConstants.UICultureList`).
pub const UI_CULTURES: [&str; 3] = ["en", "fr", "de"];

/// File name of the UI settings of an edition (`AppConstants.GetUIConfigPath`, without the folder).
pub fn ui_config_file_name(edition: GameEdition) -> &'static str {
    match edition {
        GameEdition::Enhanced => FILE_UI_CONFIG_ENHANCED,
        GameEdition::EnhancedPtc => FILE_UI_CONFIG_ENHANCED_PTC,
        GameEdition::Legacy => FILE_UI_CONFIG,
    }
}

/// Path of the UI settings of an edition in the settings folder (`%AppData%\totchinuko\trebuchet`).
pub fn ui_config_path(config_dir: &Path, edition: GameEdition) -> PathBuf {
    config_dir.join(ui_config_file_name(edition))
}

/// Sources of the server console (`ConsoleLogSource`); the value is the bit of [`UiConfig::console_filters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ConsoleLogSource {
    /// Answers of RCon commands.
    RCon = 0,
    /// The log of the server.
    ServerLog = 1,
    /// Messages of Trebuchet about the server.
    Trebuchet = 2,
}

/// Bit of a console filter that says the console is popped out into its own window.
pub const CONSOLE_POPUP_BIT: i32 = 1 << 31;
/// Filter of an instance without a stored value: server log and Trebuchet messages on.
pub const CONSOLE_FILTER_DEFAULT: i32 =
    (1 << ConsoleLogSource::ServerLog as i32) | (1 << ConsoleLogSource::Trebuchet as i32);

/// Port of `UIConfig`. Field order is the property order of the C# class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// `FoldedMenu`.
    #[serde(rename = "FoldedMenu")]
    pub folded_menu: bool,
    /// `CurrentClientProfile` (URI).
    #[serde(rename = "CurrentClientProfile", deserialize_with = "null_as_default")]
    pub current_client_profile: String,
    /// `CurrentModlistProfile` (URI).
    #[serde(rename = "CurrentModlistProfile", deserialize_with = "null_as_default")]
    pub current_modlist_profile: String,
    /// `CurrentSyncProfile` (URI).
    #[serde(rename = "CurrentSyncProfile", deserialize_with = "null_as_default")]
    pub current_sync_profile: String,
    /// `CurrentServerProfile` (URI).
    #[serde(rename = "CurrentServerProfile", deserialize_with = "null_as_default")]
    pub current_server_profile: String,
    /// `DisplayProcessPerformance`, default true.
    #[serde(rename = "DisplayProcessPerformance")]
    pub display_process_performance: bool,
    /// `DisplayWarningOnKill`, default true.
    #[serde(rename = "DisplayWarningOnKill")]
    pub display_warning_on_kill: bool,
    /// `UICulture`: "en", "fr", "de"; empty until the language was chosen.
    #[serde(rename = "UICulture", deserialize_with = "null_as_default")]
    pub ui_culture: String,
    /// `PlateformTheme` (sic), default 0.
    #[serde(rename = "PlateformTheme")]
    pub plateform_theme: i32,
    /// `Experiments`.
    #[serde(rename = "Experiments")]
    pub experiments: bool,
    /// `DebugMode`.
    #[serde(rename = "DebugMode")]
    pub debug_mode: bool,
    /// `AutoRestartAfterCrash`, default true.
    #[serde(rename = "AutoRestartAfterCrash")]
    pub auto_restart_after_crash: bool,
    /// `KeepSystemAwake`, default true.
    #[serde(rename = "KeepSystemAwake")]
    pub keep_system_awake: bool,
    /// `ExampleServerProfileCreated`: the example server save is created once; deleting it is respected.
    #[serde(rename = "ExampleServerProfileCreated")]
    pub example_server_profile_created: bool,
    /// `ConsoleHistory`: last commands and messages sent from the server console.
    #[serde(rename = "ConsoleHistory", deserialize_with = "null_items_as_default")]
    pub console_history: Vec<String>,
    /// `ConsoleFilters`: one value per instance, bit `1 << source` per [`ConsoleLogSource`], bit 31 popped out.
    #[serde(rename = "ConsoleFilters", deserialize_with = "null_items_as_default")]
    pub console_filters: Vec<i32>,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig {
            folded_menu: false,
            current_client_profile: String::new(),
            current_modlist_profile: String::new(),
            current_sync_profile: String::new(),
            current_server_profile: String::new(),
            display_process_performance: Self::DISPLAY_PROCESS_PERFORMANCE_DEFAULT,
            display_warning_on_kill: Self::DISPLAY_WARNING_ON_KILL_DEFAULT,
            ui_culture: String::new(),
            plateform_theme: Self::PLATFORM_THEME_DEFAULT,
            experiments: Self::EXPERIMENTS_DEFAULT,
            debug_mode: Self::DEBUG_MODE_DEFAULT,
            auto_restart_after_crash: Self::AUTO_RESTART_AFTER_CRASH_DEFAULT,
            keep_system_awake: Self::KEEP_SYSTEM_AWAKE_DEFAULT,
            example_server_profile_created: false,
            console_history: Vec::new(),
            console_filters: Vec::new(),
        }
    }
}

impl UiConfig {
    /// `AutoRestartAfterCrashDefault`.
    pub const AUTO_RESTART_AFTER_CRASH_DEFAULT: bool = true;
    /// `KeepSystemAwakeDefault`.
    pub const KEEP_SYSTEM_AWAKE_DEFAULT: bool = true;
    /// `DisplayProcessPerformanceDefault`.
    pub const DISPLAY_PROCESS_PERFORMANCE_DEFAULT: bool = true;
    /// `DisplayWarningOnKillDefault`.
    pub const DISPLAY_WARNING_ON_KILL_DEFAULT: bool = true;
    /// `PlatformThemeDefault`.
    pub const PLATFORM_THEME_DEFAULT: i32 = 0;
    /// `ExperimentsDefault`.
    pub const EXPERIMENTS_DEFAULT: bool = false;
    /// `DebugModeDefault`.
    pub const DEBUG_MODE_DEFAULT: bool = false;

    fn ensure_console_settings(&mut self, instance: usize) {
        if self.console_filters.len() > instance {
            return;
        }
        self.console_filters.resize(instance + 1, CONSOLE_FILTER_DEFAULT);
    }

    /// Port of `SetInstanceFilter`.
    pub fn set_instance_filter(&mut self, instance: usize, source: ConsoleLogSource, active: bool) {
        self.ensure_console_settings(instance);
        let bit = 1i32 << source as i32;
        let value = &mut self.console_filters[instance];
        *value = if active { *value | bit } else { *value & !bit };
    }

    /// Port of `GetInstanceFilter`: without a stored value the server log and Trebuchet messages are shown.
    pub fn instance_filter(&self, instance: usize, source: ConsoleLogSource) -> bool {
        match self.console_filters.get(instance) {
            None => matches!(source, ConsoleLogSource::ServerLog | ConsoleLogSource::Trebuchet),
            Some(value) => value & (1 << source as i32) != 0,
        }
    }

    /// Port of `SetInstancePopup`.
    pub fn set_instance_popup(&mut self, instance: usize, popped_out: bool) {
        self.ensure_console_settings(instance);
        let value = &mut self.console_filters[instance];
        *value = if popped_out { *value | CONSOLE_POPUP_BIT } else { *value & !CONSOLE_POPUP_BIT };
    }

    /// Port of `GetInstancePopup`.
    pub fn instance_popup(&self, instance: usize) -> bool {
        self.console_filters.get(instance).is_some_and(|value| value & CONSOLE_POPUP_BIT != 0)
    }

    /// The settings of an edition opened for the first time (`App.LoadEditionUiConfig`): the shared preferences of
    /// the Legacy settings, without the profile selections of that edition.
    pub fn seeded_from(legacy: &UiConfig) -> UiConfig {
        UiConfig {
            ui_culture: legacy.ui_culture.clone(),
            plateform_theme: legacy.plateform_theme,
            folded_menu: legacy.folded_menu,
            display_warning_on_kill: legacy.display_warning_on_kill,
            display_process_performance: legacy.display_process_performance,
            experiments: legacy.experiments,
            debug_mode: legacy.debug_mode,
            console_filters: legacy.console_filters.clone(),
            ..UiConfig::default()
        }
    }
}

/// UI settings as `App.LoadUiConfig` gives them.
#[derive(Debug)]
pub struct LoadedUiConfig {
    /// The settings (defaults when the file could not be read).
    pub config: UiConfig,
    /// Where they are saved: the file, or `<file>.unreadable` when it could not be read, so the user's settings stay
    /// for the next start.
    pub path: PathBuf,
    /// The error when the file could not be read (logged once the logger exists).
    pub error: Option<JsonFileError>,
}

/// Port of `App.LoadUiConfig`: loads (and repairs) the file, trying five times 200 ms apart (a restarting instance or
/// a scanner may hold it). When it still fails, the defaults are used and saved next to the file
/// (`<file>.unreadable`), never over it.
pub fn load_ui_config(path: &Path) -> LoadedUiConfig {
    let mut last_error = None;
    for attempt in 0..5 {
        match load_file::<UiConfig>(path) {
            Ok(config) => return LoadedUiConfig { config, path: path.to_path_buf(), error: None },
            Err(error) => {
                last_error = Some(error);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    let path = if path.as_os_str().is_empty() { PathBuf::new() } else { crate::json::side_path(path, ".unreadable") };
    LoadedUiConfig { config: UiConfig::default(), path, error: last_error }
}

/// Port of `App.LoadEditionUiConfig`: the UI settings of `edition` in `config_dir`. Legacy, or an edition whose file
/// exists, loads it. An edition opened for the first time is seeded from the Legacy settings (`legacy`, or loaded from
/// its file) and saved at once.
pub fn load_edition_ui_config(config_dir: &Path, edition: GameEdition, legacy: Option<&UiConfig>) -> LoadedUiConfig {
    let path = ui_config_path(config_dir, edition);
    if edition == GameEdition::Legacy || path.exists() {
        return load_ui_config(&path);
    }
    let loaded_legacy;
    let seed = match legacy {
        Some(seed) => seed,
        None => {
            loaded_legacy = load_ui_config(&ui_config_path(config_dir, GameEdition::Legacy)).config;
            &loaded_legacy
        }
    };
    let created = UiConfig::seeded_from(seed);
    let error = save_file(&path, &created).err();
    LoadedUiConfig { config: created, path, error }
}

/// Port of `UIConfig.SaveSharedCulture`: writes the UI language into the UI settings of every edition that has a file.
pub fn save_shared_culture(config_dir: &Path, culture: &str) -> Result<(), JsonFileError> {
    save_shared(config_dir, |config| {
        if config.ui_culture == culture {
            return false;
        }
        config.ui_culture = culture.to_string();
        true
    })
}

/// Port of `UIConfig.SaveSharedTheme`: writes the theme into the UI settings of every edition that has a file (the
/// start window applies the theme of the Legacy settings).
pub fn save_shared_theme(config_dir: &Path, theme: i32) -> Result<(), JsonFileError> {
    save_shared(config_dir, |config| {
        if config.plateform_theme == theme {
            return false;
        }
        config.plateform_theme = theme;
        true
    })
}

fn save_shared(config_dir: &Path, mut change: impl FnMut(&mut UiConfig) -> bool) -> Result<(), JsonFileError> {
    for edition in GameEdition::ALL {
        let path = ui_config_path(config_dir, edition);
        if !path.exists() {
            continue;
        }
        let mut config = load_file::<UiConfig>(&path)?;
        if change(&mut config) {
            save_file(&path, &config)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_compact};

    #[test]
    fn console_filters() {
        let mut config = UiConfig::default();
        assert!(config.instance_filter(2, ConsoleLogSource::ServerLog));
        assert!(!config.instance_filter(2, ConsoleLogSource::RCon));
        assert!(!config.instance_popup(2));
        config.set_instance_filter(2, ConsoleLogSource::RCon, true);
        assert_eq!(config.console_filters, [6, 6, 7]);
        config.set_instance_popup(0, true);
        assert_eq!(config.console_filters[0], 6 | i32::MIN);
        assert!(config.instance_popup(0));
        config.set_instance_filter(0, ConsoleLogSource::ServerLog, false);
        assert!(!config.instance_filter(0, ConsoleLogSource::ServerLog));
        let json = to_string_compact(&config).unwrap();
        assert!(json.contains(r#""ConsoleFilters":[-2147483644,6,7]"#), "{json}");
        assert_eq!(from_json_str::<UiConfig>(&json).unwrap(), config);
    }

    #[test]
    fn edition_files_are_seeded_from_legacy() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = UiConfig {
            ui_culture: "de".into(),
            plateform_theme: 2,
            current_server_profile: "trebuchet://servers/A".into(),
            console_filters: vec![7],
            debug_mode: true,
            ..UiConfig::default()
        };
        save_file(&ui_config_path(dir.path(), GameEdition::Legacy), &legacy).unwrap();
        let enhanced = load_edition_ui_config(dir.path(), GameEdition::Enhanced, None);
        assert!(enhanced.error.is_none());
        assert_eq!(enhanced.path, dir.path().join("settings.ui.enhanced.json"));
        assert_eq!(enhanced.config.ui_culture, "de");
        assert_eq!(enhanced.config.plateform_theme, 2);
        assert_eq!(enhanced.config.console_filters, [7]);
        assert!(enhanced.config.debug_mode);
        assert_eq!(enhanced.config.current_server_profile, "");
        assert!(enhanced.path.exists());

        save_shared_culture(dir.path(), "fr").unwrap();
        save_shared_theme(dir.path(), 1).unwrap();
        for edition in [GameEdition::Legacy, GameEdition::Enhanced] {
            let config = load_file::<UiConfig>(&ui_config_path(dir.path(), edition)).unwrap();
            assert_eq!((config.ui_culture.as_str(), config.plateform_theme), ("fr", 1));
        }
        assert!(!ui_config_path(dir.path(), GameEdition::EnhancedPtc).exists());
        let legacy_again = load_edition_ui_config(dir.path(), GameEdition::Legacy, None);
        assert_eq!(legacy_again.config.current_server_profile, "trebuchet://servers/A");
    }

    #[test]
    fn unreadable_settings_are_not_overwritten() {
        // App.LoadUiConfig: after five attempts the defaults are used and saved next to the file.
        let dir = tempfile::tempdir().unwrap();
        let path = ui_config_path(dir.path(), GameEdition::Legacy);
        std::fs::write(&path, r#"{"UICulture": 5}"#).unwrap();
        let loaded = load_ui_config(&path);
        assert!(loaded.error.is_some());
        assert_eq!(loaded.config, UiConfig::default());
        assert_eq!(loaded.path, dir.path().join("settings.ui.json.unreadable"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"UICulture": 5}"#);
    }

    #[test]
    fn file_names() {
        assert_eq!(ui_config_file_name(GameEdition::Legacy), "settings.ui.json");
        assert_eq!(ui_config_file_name(GameEdition::EnhancedPtc), "settings.ui.enhanced.ptc.json");
    }
}
