//! A: Spielordner von Conan Exiles (Enhanced) über Steam finden.
use crate::core::vdf::{self, Vdf};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_ID: u32 = 440900;
pub const BIN_DIR: &str = r"ConanSandbox\Binaries\Win64";
pub const SHIPPING_EXE: &str = "ConanSandbox-Win64-Shipping.exe";
pub const BATTLEYE_EXE: &str = "ConanSandbox_BE.exe";
pub const LEGACY_EXE: &str = "ConanSandbox.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum GameDirStatus {
    Enhanced,
    LegacyOnly,
    Invalid,
}

/// Gültig ist ein Ordner mit der Enhanced-Exe. Liegt nur die Legacy-Exe dort, ist das eine eigene Meldung wert.
pub fn check_game_dir(dir: &Path) -> GameDirStatus {
    let bin = dir.join(BIN_DIR);
    if bin.join(SHIPPING_EXE).is_file() {
        GameDirStatus::Enhanced
    } else if bin.join(LEGACY_EXE).is_file() || dir.join(LEGACY_EXE).is_file() {
        GameDirStatus::LegacyOnly
    } else {
        GameDirStatus::Invalid
    }
}

pub fn status_message(dir: &Path, status: GameDirStatus) -> Result<(), String> {
    match status {
        GameDirStatus::Enhanced => Ok(()),
        GameDirStatus::LegacyOnly => Err(format!(
            "Legacy-Version installiert, Slingshot braucht Enhanced ({}).",
            dir.display()
        )),
        GameDirStatus::Invalid => Err(format!(
            "Im Ordner {} wurde Conan Exiles (Enhanced) nicht gefunden.",
            dir.display()
        )),
    }
}

/// Bibliotheksordner aus libraryfolders.vdf (neues Format mit "path", altes mit Zahl -> Pfad).
pub fn library_folders_from_vdf(text: &str) -> Vec<PathBuf> {
    let Ok(root) = vdf::parse(text) else { return Vec::new() };
    let Some(folders) = root.get("libraryfolders") else { return Vec::new() };
    let mut out = Vec::new();
    for (key, value) in folders.entries() {
        match value {
            Vdf::Str(path) if key.parse::<u32>().is_ok() => out.push(PathBuf::from(path)),
            Vdf::Obj(_) => {
                if let Some(path) = value.get("path").and_then(Vdf::as_str) {
                    out.push(PathBuf::from(path));
                }
            }
            Vdf::Str(_) => {}
        }
    }
    out
}

/// installdir aus appmanifest_440900.acf.
pub fn installdir_from_acf(text: &str) -> Option<String> {
    let root = vdf::parse(text).ok()?;
    let dir = root.get("AppState")?.get("installdir")?.as_str()?.trim().to_string();
    (!dir.is_empty()).then_some(dir)
}

/// Erster Bibliotheksordner mit appmanifest_440900.acf und vorhandenem Installationsordner.
pub fn find_game_in_libraries(libraries: &[PathBuf]) -> Option<PathBuf> {
    for library in libraries {
        let steamapps = library.join("steamapps");
        let acf = steamapps.join(format!("appmanifest_{APP_ID}.acf"));
        let Ok(text) = fs::read_to_string(&acf) else { continue };
        let installdir = installdir_from_acf(&text).unwrap_or_else(|| "Conan Exiles".to_string());
        let dir = steamapps.join("common").join(installdir);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// Steam-Ordner und alle Bibliotheken, ohne Doppelte.
pub fn all_libraries(steam_root: &Path) -> Vec<PathBuf> {
    let mut out = vec![steam_root.to_path_buf()];
    if let Ok(text) = fs::read_to_string(steam_root.join("steamapps").join("libraryfolders.vdf")) {
        for path in library_folders_from_vdf(&text) {
            if !out.iter().any(|p| same_path(p, &path)) {
                out.push(path);
            }
        }
    }
    out
}

/// Steam-Ordner aus der Registry.
#[cfg(windows)]
pub fn steam_root() -> Option<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;
    let from = |hive, key: &str, value: &str| -> Option<PathBuf> {
        let k = RegKey::predef(hive).open_subkey(key).ok()?;
        let path: String = k.get_value(value).ok()?;
        let path = PathBuf::from(path.replace('/', "\\"));
        path.is_dir().then_some(path)
    };
    from(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        .or_else(|| from(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"))
        .or_else(|| from(HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"))
}

#[cfg(not(windows))]
pub fn steam_root() -> Option<PathBuf> {
    None
}

/// Spielordner automatisch suchen.
pub fn detect_game_dir() -> Result<PathBuf, String> {
    let root = steam_root().ok_or("Steam wurde auf diesem PC nicht gefunden. Bitte den Spielordner in den Einstellungen eintragen.")?;
    let dir = find_game_in_libraries(&all_libraries(&root)).ok_or(
        "Conan Exiles wurde in keiner Steam-Bibliothek gefunden. Bitte den Spielordner in den Einstellungen eintragen.",
    )?;
    status_message(&dir, check_game_dir(&dir))?;
    Ok(dir)
}

/// Eingetragener Ordner (wenn nicht leer) oder automatisch erkannter.
pub fn effective_game_dir(configured: &str) -> Result<PathBuf, String> {
    let configured = configured.trim();
    if configured.is_empty() {
        return detect_game_dir();
    }
    let dir = PathBuf::from(configured);
    status_message(&dir, check_game_dir(&dir))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY_NEW: &str = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"apps"
		{
			"228980"		"0"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"apps"
		{
			"440900"		"123"
		}
	}
}
"#;

    const LIBRARY_OLD: &str = r#"
"LibraryFolders"
{
	"TimeNextStatsReport"		"1234"
	"ContentStatsID"		"-42"
	"1"		"E:\\Spiele\\Steam"
}
"#;

    const ACF: &str = r#"
"AppState"
{
	"appid"		"440900"
	"name"		"Conan Exiles"
	"installdir"		"Conan Exiles"
	"UserConfig"
	{
		"language"		"german"
	}
}
"#;

    #[test]
    fn reads_library_folders_in_both_formats() {
        assert_eq!(
            library_folders_from_vdf(LIBRARY_NEW),
            vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"D:\SteamLibrary")]
        );
        assert_eq!(library_folders_from_vdf(LIBRARY_OLD), vec![PathBuf::from(r"E:\Spiele\Steam")]);
        assert!(library_folders_from_vdf("kaputt {").is_empty());
    }

    #[test]
    fn reads_installdir() {
        assert_eq!(installdir_from_acf(ACF).as_deref(), Some("Conan Exiles"));
        assert_eq!(installdir_from_acf("\"AppState\" { }"), None);
    }

    #[test]
    fn finds_game_and_checks_edition() {
        let tmp = tempfile::tempdir().unwrap();
        let lib1 = tmp.path().join("lib1");
        let lib2 = tmp.path().join("lib2");
        fs::create_dir_all(lib1.join("steamapps")).unwrap();
        let game = lib2.join("steamapps").join("common").join("Conan Exiles");
        fs::create_dir_all(game.join(BIN_DIR)).unwrap();
        fs::write(lib2.join("steamapps").join("appmanifest_440900.acf"), ACF).unwrap();

        let found = find_game_in_libraries(&[lib1.clone(), lib2.clone()]).unwrap();
        assert_eq!(found, game);
        assert_eq!(check_game_dir(&game), GameDirStatus::Invalid);

        fs::write(game.join(BIN_DIR).join(LEGACY_EXE), b"").unwrap();
        assert_eq!(check_game_dir(&game), GameDirStatus::LegacyOnly);
        assert!(status_message(&game, GameDirStatus::LegacyOnly).unwrap_err().contains("Legacy"));

        fs::write(game.join(BIN_DIR).join(SHIPPING_EXE), b"").unwrap();
        assert_eq!(check_game_dir(&game), GameDirStatus::Enhanced);
        assert!(effective_game_dir(&game.to_string_lossy()).is_ok());
        assert!(effective_game_dir(&lib1.to_string_lossy()).is_err());
    }

    #[test]
    fn libraries_without_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Steam");
        fs::create_dir_all(root.join("steamapps")).unwrap();
        let vdf = format!(
            "\"libraryfolders\" {{ \"0\" {{ \"path\" \"{}\" }} \"1\" {{ \"path\" \"D:\\\\Lib\" }} }}",
            root.to_string_lossy().replace('\\', "\\\\")
        );
        fs::write(root.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        assert_eq!(all_libraries(&root), vec![root.clone(), PathBuf::from(r"D:\Lib")]);
    }
}
