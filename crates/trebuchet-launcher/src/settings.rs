//! The settings of the edition shared by the GUI, the bot host and the launcher (`AppSetup.Config` of the C# version).
//!
//! A [`SettingsStore`] holds the [`Config`] behind a lock that is only ever held briefly (never across an `await`),
//! saves it as `settings.<edition>.json` and tells subscribers about every change, so the launcher reads the instance
//! count, the selected saves and the notification texts fresh each time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use tokio::sync::watch;
use trebuchet_data::Config;
use trebuchet_data::json::{JsonFileError, save_file};

/// The shared settings.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    config: Arc<RwLock<Config>>,
    path: Option<PathBuf>,
    changes: Arc<watch::Sender<u64>>,
}

impl SettingsStore {
    /// Settings kept in memory only (tests, a host without a settings file).
    pub fn new(config: Config) -> Self {
        Self { config: Arc::new(RwLock::new(config)), path: None, changes: Arc::new(watch::channel(0).0) }
    }

    /// Settings saved to `path` by [`SettingsStore::save`].
    pub fn with_path(config: Config, path: impl Into<PathBuf>) -> Self {
        Self { path: Some(path.into()), ..Self::new(config) }
    }

    /// The file the settings are saved to.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Reads the settings (the lock is held only during `read`).
    pub fn read<R>(&self, read: impl FnOnce(&Config) -> R) -> R {
        read(&self.config.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// A copy of the settings.
    pub fn get(&self) -> Config {
        self.read(Config::clone)
    }

    /// Changes the settings and tells the subscribers (not saved: see [`SettingsStore::save`]).
    pub fn update<R>(&self, change: impl FnOnce(&mut Config) -> R) -> R {
        let result = change(&mut self.config.write().unwrap_or_else(PoisonError::into_inner));
        self.changes.send_modify(|version| *version += 1);
        result
    }

    /// Writes the settings to their file (atomically, keeping a `.bak`); nothing without a path.
    pub fn save(&self) -> Result<(), JsonFileError> {
        let Some(path) = &self.path else { return Ok(()) };
        let config = self.get();
        save_file(path, &config)
    }

    /// A counter that grows with every change.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_announced_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.enhanced.json");
        let store = SettingsStore::with_path(Config::default(), &path);
        let changes = store.subscribe();
        store.update(|config| config.server_instance_count = 2);
        assert!(changes.has_changed().unwrap());
        assert_eq!(store.read(|config| config.server_instance_count), 2);
        store.save().unwrap();
        let saved: Config = trebuchet_data::json::load_file(&path).unwrap();
        assert_eq!(saved.server_instance_count, 2);
        assert!(SettingsStore::new(Config::default()).save().is_ok());
    }
}
