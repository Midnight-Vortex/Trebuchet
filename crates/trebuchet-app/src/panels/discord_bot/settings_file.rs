//! The settings of the bot as Trebuchet loaded them (port of `DiscordBotSettingsFile`). A file that can not be read
//! must not stop Trebuchet: the bot then gets settings that allow nothing (it does not start), the panel shows the
//! error and saves nothing, and the unreadable file stays untouched for the user to repair.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use trebuchet_discord::DiscordBotConfig;
use trebuchet_discord::service::SharedBotConfig;

pub struct DiscordBotSettingsFile {
    /// The settings, shared with the bot (it changes the admin channel and the status messages under this lock).
    pub config: SharedBotConfig,
    /// `discord-bot.<edition>.json`.
    pub path: PathBuf,
    /// `discord-bot.<edition>.token`; the webhooks are next to it.
    pub token_path: PathBuf,
    /// Why the settings could not be read; `None` when they were.
    pub load_error: Option<String>,
    /// Saved to disk (not sample data).
    persistent: bool,
}

impl DiscordBotSettingsFile {
    /// Reads the settings strictly (`Load`): a damaged file is not repaired from its backup (the backup may still hold
    /// users or roles that were removed on purpose); the bot stays off until someone looks at the file. A missing file
    /// gives settings that allow nothing.
    pub fn load(path: &Path) -> Self {
        let token_path = DiscordBotConfig::token_path(path);
        match DiscordBotConfig::load_strict(path) {
            Ok(config) => Self::new(config, path.to_path_buf(), token_path, None, true),
            Err(error) => {
                tracing::error!(
                    "The Discord bot settings {} could not be read, the bot stays off: {error}",
                    path.display()
                );
                // Should anything save these defaults, they go next to the real file, never over it.
                let mut fallback = path.as_os_str().to_owned();
                fallback.push(".unreadable");
                let config = DiscordBotConfig::create(PathBuf::from(fallback));
                Self::new(config, path.to_path_buf(), token_path, Some(error.to_string()), true)
            }
        }
    }

    /// Settings that are never written (sample data).
    pub fn in_memory(config: DiscordBotConfig) -> Self {
        Self::new(config, PathBuf::new(), PathBuf::new(), None, false)
    }

    fn new(
        config: DiscordBotConfig,
        path: PathBuf,
        token_path: PathBuf,
        load_error: Option<String>,
        persistent: bool,
    ) -> Self {
        Self { config: Arc::new(Mutex::new(config)), path, token_path, load_error, persistent }
    }

    /// The settings could be read: they may be edited, saved and started.
    pub fn is_loaded(&self) -> bool {
        self.load_error.is_none()
    }

    /// The settings are written to disk.
    #[cfg(test)]
    pub fn is_persistent(&self) -> bool {
        self.persistent
    }

    /// The settings, locked against the bot.
    pub fn lock(&self) -> MutexGuard<'_, DiscordBotConfig> {
        self.config.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes the settings to their file (crash safe); sample data is never written.
    pub fn write(&self, config: &DiscordBotConfig) -> Result<(), String> {
        if !self.persistent {
            return Ok(());
        }
        config.save().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::discord_bot::editor::DiscordBotSettingsEditor;
    use crate::panels::discord_bot::editor::tests::{CHANNEL, valid_config};
    use trebuchet_discord::{BotCommand, BotPolicy};

    #[test]
    fn no_settings_file_means_off_and_fail_closed() {
        let root = tempfile::tempdir().unwrap();
        let missing = DiscordBotSettingsFile::load(&root.path().join("missing.json"));
        let config = missing.lock().clone();
        assert!(missing.is_loaded() && !BotPolicy::create(Some(&config)).is_valid() && !config.auto_start);
        assert_eq!(missing.token_path, root.path().join("missing.token"));
        assert!(!root.path().join("missing.json").exists(), "Nothing is created by loading");
    }

    #[test]
    fn unreadable_settings_are_reported_and_never_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let newer = root.path().join("newer.json");
        let newer_json = "{ \"GuildId\": { \"Future\": true }, \"AutoStart\": true }";
        std::fs::write(&newer, newer_json).unwrap();
        let unreadable = DiscordBotSettingsFile::load(&newer);
        let config = unreadable.lock().clone();
        assert!(!unreadable.is_loaded() && unreadable.load_error.as_deref().is_some_and(|e| !e.is_empty()));
        assert!(!config.auto_start && !BotPolicy::create(Some(&config)).is_valid(), "It allows nothing");
        assert!(
            config.file_path != newer && config.file_path.to_string_lossy().ends_with(".unreadable"),
            "The defaults would never be saved over the unreadable file"
        );
        assert_eq!(std::fs::read_to_string(&newer).unwrap(), newer_json, "The unreadable file stays untouched");

        // A damaged file is NOT repaired from its backup: the backup may hold users that were removed on purpose.
        let damaged_path = root.path().join("damaged.json");
        let mut good = valid_config(&damaged_path);
        good.auto_start = true;
        good.save().unwrap();
        std::fs::copy(&damaged_path, root.path().join("damaged.json.bak")).unwrap();
        for broken in ["{ \"GuildId\": ", "   ", "[]"] {
            std::fs::write(&damaged_path, broken).unwrap();
            let damaged = DiscordBotSettingsFile::load(&damaged_path);
            let config = damaged.lock().clone();
            let corrupt = std::fs::read_dir(root.path())
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("damaged.json.corrupt-"));
            assert!(
                !damaged.is_loaded()
                    && !config.auto_start
                    && !BotPolicy::create(Some(&config)).is_valid()
                    && std::fs::read_to_string(&damaged_path).unwrap() == broken
                    && !corrupt,
                "A damaged settings file ('{}') is not repaired from the backup",
                broken.trim()
            );
        }
    }

    #[test]
    fn null_lists_allow_nothing_and_do_not_crash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("nulls.json");
        std::fs::write(
            &path,
            "{ \"GuildId\": \"100000000000000001\", \"AllowedUserIds\": null, \"AllowedRoleIds\": null, \
             \"AllowedChannelIds\": null, \"EnabledCommands\": null, \"PostponeChoices\": null, \
             \"StatusMessageIds\": null, \"Language\": null }",
        )
        .unwrap();
        let nulls = DiscordBotSettingsFile::load(&path);
        let config = nulls.lock().clone();
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&config);
        assert!(
            nulls.is_loaded()
                && !BotPolicy::create(Some(&config)).is_valid()
                && !config.is_enabled(BotCommand::Status)
                && config.language == "de"
        );
    }

    #[test]
    fn sample_settings_are_never_written() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sample.json");
        let mut config = valid_config(&path);
        config.set_admin_channel(CHANNEL).unwrap();
        let sample = DiscordBotSettingsFile::in_memory(config);
        let snapshot = sample.lock().clone();
        assert!(sample.is_loaded() && !sample.is_persistent());
        assert!(sample.write(&snapshot).is_ok() && !path.exists(), "Sample data is never written");
    }
}
