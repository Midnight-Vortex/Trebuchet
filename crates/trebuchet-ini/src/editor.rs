//! The server INI tabs of the console (Engine.ini, ServerSettings.ini, Game.ini): loading the text into the editor
//! and saving it back (port of `IniFileTabViewModel.OnReload` and `OnSave` in `Trebuchet/ViewModels/ConsoleTabs.cs`).

use crate::error::IniError;
use crate::text::{self, with_suffix};
use std::fs;
use std::path::Path;

/// Suffix of the copy of the previous file kept by a save.
pub const BACKUP_SUFFIX: &str = ".bak";

/// The text of the file for the editor, `None` if it does not exist yet (the tab then says "not created")
/// (`IniFileTabViewModel.OnReload`: `File.ReadAllTextAsync`, byte order mark detected, invalid bytes replaced).
pub fn load_for_editor(path: &Path) -> Result<Option<String>, IniError> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| IniError::io(path, e))?;
    Ok(Some(text::decode(&bytes).0))
}

/// Saves the edited text (`IniFileTabViewModel.OnSave`): creates the folder, copies the current file to
/// `<path>.bak` (replacing an older backup) and writes the text as UTF-8 without byte order mark, as typed (no
/// parsing, line endings unchanged).
pub fn save_from_editor(path: &Path, text: &str) -> Result<(), IniError> {
    if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        fs::create_dir_all(folder).map_err(|e| IniError::io(folder, e))?;
    }
    if path.is_file() {
        let backup = with_suffix(path, BACKUP_SUFFIX);
        fs::copy(path, &backup).map_err(|e| IniError::io(&backup, e))?;
    }
    fs::write(path, text).map_err(|e| IniError::io(path, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::TextEncoding;

    #[test]
    fn save_keeps_a_backup_and_writes_plain_utf8() {
        let root = tempfile::tempdir().expect("temp dir");
        let path = root.path().join("Config").join("WindowsServer").join("Engine.ini");
        assert_eq!(load_for_editor(&path).expect("load"), None, "not created yet");

        save_from_editor(&path, "[URL]\r\nPort=7777\r\n").expect("first save");
        assert!(!with_suffix(&path, BACKUP_SUFFIX).exists(), "nothing to back up the first time");
        assert_eq!(fs::read(&path).expect("read"), b"[URL]\r\nPort=7777\r\n");

        fs::write(&path, TextEncoding::Utf16Le.encode("[URL]\nPort=7778\n")).expect("utf-16 file");
        assert_eq!(load_for_editor(&path).expect("load").as_deref(), Some("[URL]\nPort=7778\n"));
        save_from_editor(&path, "[URL]\nPort=7779 é\n").expect("second save");
        assert_eq!(
            fs::read(with_suffix(&path, BACKUP_SUFFIX)).expect("backup"),
            TextEncoding::Utf16Le.encode("[URL]\nPort=7778\n"),
            "the backup is the old file byte for byte"
        );
        assert_eq!(fs::read(&path).expect("read"), "[URL]\nPort=7779 é\n".as_bytes(), "UTF-8 without BOM");
        // Even text Yuu.Ini would reject is saved as typed.
        save_from_editor(&path, "not an ini line").expect("third save");
        assert_eq!(load_for_editor(&path).expect("load").as_deref(), Some("not an ini line"));
        assert_eq!(fs::read_to_string(with_suffix(&path, BACKUP_SUFFIX)).expect("backup"), "[URL]\nPort=7779 é\n");
    }
}
