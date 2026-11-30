//! The INI tabs of a console: Engine.ini, ServerSettings.ini and Game.ini of the save of the instance, editable with
//! Reload and Save (port of `IniFileTabViewModel` in `ConsoleTabs.cs` and of `IniHighlighting.xshd`).
//!
//! Loading and saving are `trebuchet_ini::editor` (byte order mark detected; the save keeps the old file as `.bak`
//! and writes UTF-8 without byte order mark, as typed).

use crate::i18n::Lang;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// One of the edited server INI files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IniFile {
    Engine,
    ServerSettings,
    Game,
}

impl IniFile {
    /// In the order of the tabs.
    pub const ALL: [IniFile; 3] = [Self::Engine, Self::ServerSettings, Self::Game];

    /// Name without extension, as `server_ini_path` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Engine => "Engine",
            Self::ServerSettings => "ServerSettings",
            Self::Game => "Game",
        }
    }

    /// The tab label (`iniName + ".ini"`).
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Engine => "Engine.ini",
            Self::ServerSettings => "ServerSettings.ini",
            Self::Game => "Game.ini",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Engine => 0,
            Self::ServerSettings => 1,
            Self::Game => 2,
        }
    }
}

/// Path of a server INI in a save folder (`GetServerIniPath`).
pub fn ini_path(save_folder: &Path, file: IniFile) -> PathBuf {
    trebuchet_ini::server_ini_path(save_folder, file.name())
}

/// The editor of one INI file.
#[derive(Debug, Clone, Default)]
pub struct IniTab {
    /// The text in the editor.
    pub text: String,
    /// The text as loaded or last saved (the tab is dirty while they differ).
    loaded: String,
    /// The file, `None` when the instance has no save (`FilePath`).
    pub path: Option<PathBuf>,
    /// The result of the last load or save (`Status`).
    pub status: String,
    /// Loaded at least once (the tab loads when it is opened and not dirty).
    pub loaded_once: bool,
}

impl IniTab {
    /// Edited and not saved (`IsDirty`).
    pub fn is_dirty(&self) -> bool {
        self.text != self.loaded
    }

    /// Opens the tab: loads the file unless the editor holds unsaved changes (`LoadIfClean`).
    pub fn load_if_clean(&mut self, path: Option<PathBuf>, lang: Lang) {
        if !self.is_dirty() {
            self.reload(path, lang);
        }
    }

    /// Reads the file again (`OnReload`): no save gives an empty editor, a missing file an empty one with a note, an
    /// error keeps the text and shows the message.
    pub fn reload(&mut self, path: Option<PathBuf>, lang: Lang) {
        self.loaded_once = true;
        self.path = path.clone();
        let Some(path) = path else {
            self.set_loaded(String::new());
            self.status = lang.tr("ConsoleIniNoProfile").to_string();
            return;
        };
        match trebuchet_ini::editor::load_for_editor(&path) {
            Ok(Some(text)) => {
                self.set_loaded(text);
                self.status.clear();
            }
            Ok(None) => {
                self.set_loaded(String::new());
                self.status = lang.tr("ConsoleIniNotCreated").to_string();
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    /// Saves the editor (`OnSave`): the old file becomes `.bak`; nothing happens without a save.
    pub fn save(&mut self, path: Option<PathBuf>, lang: Lang) {
        let Some(path) = path else { return };
        self.path = Some(path.clone());
        match trebuchet_ini::editor::save_from_editor(&path, &self.text) {
            Ok(()) => self.saved(lang),
            Err(e) => self.status = e.to_string(),
        }
    }

    /// Takes the editor text as saved and says when (also the sample data, which writes nothing).
    pub fn saved(&mut self, lang: Lang) {
        self.loaded = self.text.clone();
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        self.status = lang.tf("ConsoleIniSaved", &[&time]);
    }

    /// Text shown as loaded (sample data).
    pub fn set_loaded(&mut self, text: String) {
        self.loaded = text.clone();
        self.text = text;
    }
}

/// Colours of the INI highlighting (`IniHighlighting.xshd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IniStyle {
    /// `[Section]`.
    Section,
    /// The key before `=`.
    Key,
    /// A line starting with `;` or `#`.
    Comment,
    /// Values and everything else.
    Text,
}

/// The highlighted parts of an INI text (byte ranges covering the whole text, line breaks included).
pub fn highlight(text: &str) -> Vec<(Range<usize>, IniStyle)> {
    let mut parts = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        let content = line.trim_end_matches(['\r', '\n']);
        let trimmed = content.trim_start();
        if trimmed.starts_with(';') || trimmed.starts_with('#') {
            parts.push((start..end, IniStyle::Comment));
        } else if trimmed.starts_with('[') && trimmed.trim_end().ends_with(']') {
            parts.push((start..end, IniStyle::Section));
        } else if let Some(eq) = content.find('=').filter(|&eq| eq > 0 && !content[..eq].contains(['[', ';', '#'])) {
            if content[..eq].trim().is_empty() {
                parts.push((start..end, IniStyle::Text));
            } else {
                parts.push((start..start + eq, IniStyle::Key));
                parts.push((start + eq..end, IniStyle::Text));
            }
        } else {
            parts.push((start..end, IniStyle::Text));
        }
        start = end;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_sections_keys_and_comments() {
        let text = "[ServerSettings]\r\nAdminPassword=secret\n; note\n  # other\nno key\n=value\nPort=7777";
        let parts: Vec<(&str, IniStyle)> = highlight(text).into_iter().map(|(r, s)| (&text[r], s)).collect();
        assert_eq!(
            parts,
            [
                ("[ServerSettings]\r\n", IniStyle::Section),
                ("AdminPassword", IniStyle::Key),
                ("=secret\n", IniStyle::Text),
                ("; note\n", IniStyle::Comment),
                ("  # other\n", IniStyle::Comment),
                ("no key\n", IniStyle::Text),
                ("=value\n", IniStyle::Text),
                ("Port", IniStyle::Key),
                ("=7777", IniStyle::Text),
            ]
        );
        assert!(highlight("").is_empty());
    }

    #[test]
    fn reload_and_save_keep_a_backup() {
        let root = tempfile::tempdir().expect("temp dir");
        let path = ini_path(root.path(), IniFile::Game);
        assert!(path.ends_with("Config/WindowsServer/Game.ini") || path.ends_with("Config\\WindowsServer\\Game.ini"));
        let mut tab = IniTab::default();
        tab.reload(None, Lang::En);
        assert_eq!(tab.status, Lang::En.tr("ConsoleIniNoProfile"));
        tab.reload(Some(path.clone()), Lang::En);
        assert_eq!(tab.status, Lang::En.tr("ConsoleIniNotCreated"));
        assert!(!tab.is_dirty() && tab.loaded_once);

        tab.text = "[RconPlugin]\nRconEnabled=True\n".into();
        assert!(tab.is_dirty());
        tab.load_if_clean(Some(path.clone()), Lang::En);
        assert!(tab.is_dirty(), "unsaved changes stay when the tab is opened again");
        tab.save(Some(path.clone()), Lang::En);
        assert!(!tab.is_dirty());
        assert!(tab.status.contains(".bak"), "{}", tab.status);
        assert_eq!(std::fs::read_to_string(&path).expect("saved"), "[RconPlugin]\nRconEnabled=True\n");

        tab.text = "changed".into();
        tab.save(Some(path.clone()), Lang::En);
        let backup = trebuchet_data::json::storage::side_path(&path, ".bak");
        assert_eq!(std::fs::read_to_string(backup).expect("backup"), "[RconPlugin]\nRconEnabled=True\n");
        tab.text = "lost".into();
        tab.reload(Some(path), Lang::En);
        assert_eq!(tab.text, "changed", "Reload reads the file over unsaved changes");
    }
}
