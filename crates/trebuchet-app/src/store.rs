//! The settings files of the app, in the same places and formats as the original:
//! `settings.<live|enhanced|enhanced.ptc>.json` ([`Config`]), `settings.ui[.enhanced][.ptc].json` ([`UiConfig`]),
//! plus `downloads.json`, new in the Rust version (which downloader, fallback, path of DepotDownloader; the C# version
//! does not know it and leaves it alone).
//!
//! The files are read at start. A change marks its file, which is written shortly after (several changes in a row,
//! e.g. while dragging a slider, give one write) and in any case when the window closes. A file that cannot be read
//! because it comes from a newer version is never overwritten: its defaults are used and the problem is shown.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use trebuchet_core::GameEdition;
use trebuchet_data::files::{AppPaths, app_config_dir, config_path};
use trebuchet_data::json::{JsonFileError, load_file, save_file};
use trebuchet_data::ui_config::{LoadedUiConfig, save_shared_culture, save_shared_theme};
use trebuchet_data::{Config, UiConfig};
use trebuchet_steam::BackendSettings;

/// Name of the file with the download settings, shared by all editions.
pub const DOWNLOADS_FILE: &str = "downloads.json";

/// How long after the last change a file is written.
const SAVE_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum File {
    Config,
    Ui,
    Downloads,
}

impl File {
    const ALL: [File; 3] = [File::Config, File::Ui, File::Downloads];

    fn index(self) -> usize {
        self as usize
    }
}

pub struct Store {
    pub edition: GameEdition,
    pub config_dir: PathBuf,
    pub config: Config,
    pub ui: UiConfig,
    pub backend: BackendSettings,
    /// Where each file is written; `None`: not written (sample data, or a file of a newer version).
    targets: [Option<PathBuf>; 3],
    dirty: [Option<Instant>; 3],
    /// Problems with the files, shown in the settings.
    pub problems: Vec<String>,
    /// The settings file of the edition existed at the start (otherwise the first launch asks how Trebuchet is used).
    pub config_existed: bool,
    /// Grows with every change of the edition settings (the launcher gets them again).
    pub config_version: u64,
}

impl Store {
    /// Reads the settings of `edition` from `%APPDATA%\totchinuko\trebuchet` (or the folder of this system).
    pub fn load(edition: GameEdition, ui: &LoadedUiConfig) -> Self {
        Self::from_startup(edition, app_config_dir(), ui)
    }

    fn from_startup(edition: GameEdition, config_dir: PathBuf, loaded: &LoadedUiConfig) -> Self {
        let mut problems = Vec::new();
        let mut note = |e: &JsonFileError| {
            tracing::warn!("{e}");
            problems.push(e.to_string());
        };

        let path = config_path(&config_dir, edition);
        let config_existed = path.is_file();
        let (config, config_target) = match load_file::<Config>(&path) {
            Ok(config) => (config, Some(path)),
            Err(e) => {
                note(&e);
                (Config::default(), None)
            }
        };

        if let Some(e) = &loaded.error {
            note(e);
        }
        let ui_target = (!loaded.path.as_os_str().is_empty()).then(|| loaded.path.clone());

        let path = config_dir.join(DOWNLOADS_FILE);
        let (mut backend, backend_target) = match load_file::<BackendSettings>(&path) {
            Ok(backend) => (backend, Some(path)),
            Err(e) => {
                note(&e);
                (BackendSettings::default(), None)
            }
        };
        backend.max_downloads = config.max_downloads.clamp(1, 16) as usize;

        Self {
            edition,
            config_dir,
            config,
            ui: loaded.config.clone(),
            backend,
            targets: [config_target, ui_target, backend_target],
            dirty: [None; 3],
            problems,
            config_existed,
            config_version: 0,
        }
    }

    /// Defaults that are never written (sample data for screenshots).
    pub fn in_memory(edition: GameEdition) -> Self {
        let config = Config { server_instance_count: 3, manage_client: true, ..Config::default() };
        let ui = UiConfig { ui_culture: "de".into(), ..UiConfig::default() };
        Self {
            edition,
            config_dir: PathBuf::new(),
            config,
            ui,
            backend: BackendSettings::default(),
            targets: [None, None, None],
            dirty: [None; 3],
            problems: Vec::new(),
            config_existed: true,
            config_version: 0,
        }
    }

    /// The settings are written to disk (not sample data).
    pub fn is_persistent(&self) -> bool {
        self.targets[File::Config.index()].is_some()
    }

    /// Folders of this edition (profiles, data, instances) as the settings give them.
    pub fn paths(&self) -> AppPaths {
        AppPaths::from_config(&self.config, self.edition)
    }

    /// What the original does before the window opens (`App.OnFrameworkInitializationCompleted`): after a move of the
    /// saves and profiles the old folders go ([`trebuchet_migrate::profile_move::finish_cleanup`]); a missing
    /// directory of the saves stops the start (the profile menus would create empty default saves there); then the
    /// folders and the `GameSaved` link are set up (`AppFiles.SetupFolders`). `Err`: the message to show before closing.
    pub fn startup(&mut self, lang: trebuchet_i18n::Lang) -> Result<(), String> {
        if !self.is_persistent() {
            return Ok(());
        }
        let paths = self.paths();
        let old = self.config.profile_directory_cleanup.clone();
        if let Some(result) = trebuchet_migrate::profile_move::finish_cleanup(&old, &paths.profile_root(), self.edition)
        {
            tracing::info!("{result}");
            self.config.profile_directory_cleanup.clear();
            if let Err(e) = self.save_now(File::Config) {
                tracing::warn!("The settings could not be saved ({e}).");
            }
        }
        if !paths.is_profile_root_available() {
            let settings = self.path(File::Config).map(|p| p.display().to_string()).unwrap_or_default();
            return Err(lang.tf("ProfileDirectoryMissing", &[&self.config.profile_directory, &settings]));
        }
        let files = trebuchet_data::files::AppFiles::new(&paths);
        if let Err(e) = files.setup_folders(&paths) {
            tracing::warn!("cannot create the folders of Trebuchet: {e}");
        }
        if cfg!(windows)
            && let Err(e) =
                trebuchet_os::links::setup_game_saved_junction(&paths.primary_junction(), &paths.empty_junction())
        {
            tracing::warn!("cannot set up the GameSaved link: {e}");
        }
        Ok(())
    }

    /// `file` changed: write it soon.
    pub fn changed(&mut self, file: File) {
        if matches!(file, File::Config | File::Downloads) {
            self.config_version += 1;
        }
        if file == File::Downloads {
            // The number of parallel downloads is `MaxDownloads` of the edition settings, as in the original.
            self.config.max_downloads = self.backend.max_downloads.clamp(1, 16) as i32;
            self.dirty[File::Config.index()] = Some(Instant::now());
        }
        self.dirty[file.index()] = Some(Instant::now());
    }

    /// The theme changed: keep it in every edition (the start window uses the Legacy one), like `SaveSharedTheme`.
    pub fn theme_changed(&mut self) {
        self.changed(File::Ui);
        if self.is_persistent()
            && let Err(e) = save_shared_theme(&self.config_dir, self.ui.plateform_theme)
        {
            tracing::warn!("{e}");
        }
    }

    /// The language changed: keep it in every edition, like `SaveSharedCulture`.
    pub fn culture_changed(&mut self) {
        self.changed(File::Ui);
        if self.is_persistent()
            && let Err(e) = save_shared_culture(&self.config_dir, &self.ui.ui_culture)
        {
            tracing::warn!("{e}");
        }
    }

    /// Writes the files whose last change is older than the delay. Returns when to look again.
    pub fn flush_due(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Duration> = None;
        for file in File::ALL {
            let Some(at) = self.dirty[file.index()] else { continue };
            let age = now.saturating_duration_since(at);
            if age >= SAVE_DELAY {
                self.write(file);
            } else {
                let wait = SAVE_DELAY - age;
                next = Some(next.map_or(wait, |n| n.min(wait)));
            }
        }
        next
    }

    /// Writes every changed file now (the window closes).
    pub fn flush(&mut self) {
        for file in File::ALL {
            if self.dirty[file.index()].is_some() {
                self.write(file);
            }
        }
    }

    /// Writes `file` now and tells whether that worked (a change that must be on disk before it applies).
    pub fn save_now(&mut self, file: File) -> Result<(), String> {
        self.dirty[file.index()] = None;
        let Some(path) = self.targets[file.index()].clone() else {
            return Err("these settings are not saved".into());
        };
        let result = match file {
            File::Config => save_file(&path, &self.config),
            File::Ui => save_file(&path, &self.ui),
            File::Downloads => save_file(&path, &self.backend),
        };
        result.map_err(|e| e.to_string())
    }

    fn write(&mut self, file: File) {
        self.dirty[file.index()] = None;
        let Some(path) = self.targets[file.index()].clone() else { return };
        let result = match file {
            File::Config => save_file(&path, &self.config),
            File::Ui => save_file(&path, &self.ui),
            File::Downloads => save_file(&path, &self.backend),
        };
        if let Err(e) = result {
            tracing::warn!("{e}");
            self.problems.push(e.to_string());
        }
    }

    /// The file of `file`, if it is written.
    pub fn path(&self, file: File) -> Option<&Path> {
        self.targets[file.index()].as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_data::ui_config::load_edition_ui_config;

    fn load_from(edition: GameEdition, config_dir: PathBuf) -> Store {
        let ui = load_edition_ui_config(&config_dir, edition, None);
        Store::from_startup(edition, config_dir, &ui)
    }

    #[test]
    fn startup_preserves_first_ui_load_and_fallback_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let edition = GameEdition::Enhanced;
        let path = trebuchet_data::ui_config::ui_config_path(root, edition);
        std::fs::write(&path, r#"{"FoldedMenu":"unknown"}"#).unwrap();
        let loaded = load_edition_ui_config(root, edition, None);
        let error = loaded.error.as_ref().unwrap().to_string();
        let replacement =
            UiConfig { ui_culture: "en".into(), folded_menu: !loaded.config.folded_menu, ..Default::default() };
        save_file(&path, &replacement).unwrap();
        let mut store = Store::from_startup(edition, root.into(), &loaded);
        assert_eq!(store.problems, [error]);
        assert_eq!(store.ui.folded_menu, loaded.config.folded_menu);
        assert_eq!(store.path(File::Ui), Some(loaded.path.as_path()));
        store.save_now(File::Ui).unwrap();
        assert_eq!(load_file::<UiConfig>(&path).unwrap().folded_menu, replacement.folded_menu);
    }

    #[test]
    fn writes_after_the_delay_and_keeps_newer_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mut store = load_from(GameEdition::Enhanced, root.clone());
        assert!(store.problems.is_empty(), "{:?}", store.problems);
        // The Enhanced UI settings are seeded from Legacy and written at once.
        assert!(root.join("settings.ui.enhanced.json").exists());

        store.config.auto_update_status = 2;
        store.changed(File::Config);
        assert!(store.flush_due().is_some());
        store.flush();
        let again = load_from(GameEdition::Enhanced, root.clone());
        assert_eq!(again.config.auto_update_status, 2);

        store.backend.max_downloads = 12;
        store.changed(File::Downloads);
        store.flush();
        let again = load_from(GameEdition::Enhanced, root.clone());
        assert_eq!(again.config.max_downloads, 12);
        assert_eq!(again.backend.max_downloads, 12);

        // A file of a newer version (well formed, other shape) is not overwritten.
        let path = root.join("settings.enhanced.json");
        std::fs::write(&path, r#"{"AutoUpdateStatus": "soon"}"#).unwrap();
        let mut newer = load_from(GameEdition::Enhanced, root.clone());
        assert_eq!(newer.problems.len(), 1);
        newer.config.verify_all = true;
        newer.changed(File::Config);
        newer.flush();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"AutoUpdateStatus": "soon"}"#);
    }

    #[test]
    fn sample_data_is_never_written() {
        let mut store = Store::in_memory(GameEdition::Enhanced);
        assert!(!store.is_persistent());
        store.changed(File::Config);
        store.flush();
        assert!(store.path(File::Config).is_none());
    }
}
