//! Datenordner: neben der Exe (<exe>\data), sonst %LOCALAPPDATA%\SuL-Launcher, oder ein eigener Ordner.
use crate::core::fsutil;
use std::fs;
use std::path::{Path, PathBuf};

const REDIRECT_FILE: &str = "datenordner.txt";

#[derive(Debug, Clone)]
pub struct DataDir {
    /// Der benutzte Datenordner.
    pub path: PathBuf,
    /// Grundordner (neben der Exe oder Ausweichordner); hier liegt die Umleitung auf einen eigenen Ordner.
    pub base: PathBuf,
    /// true, wenn der Ordner neben der Exe nicht beschreibbar war.
    pub fallback: bool,
    /// true, wenn ein eigener Ordner eingestellt ist.
    pub custom: bool,
}

impl DataDir {
    pub fn settings_file(&self) -> PathBuf { self.path.join("settings.json") }
    pub fn state_file(&self) -> PathBuf { self.path.join("state.json") }
    pub fn modlist_file(&self) -> PathBuf { self.path.join("modlist.txt") }
    pub fn steamcmd_dir(&self) -> PathBuf { self.path.join("steamcmd") }
    pub fn mods_dir(&self) -> PathBuf { self.path.join("mods") }
    pub fn logs_dir(&self) -> PathBuf { self.path.join("logs") }
    pub fn downloads_dir(&self) -> PathBuf { self.path.join("downloads") }
}

pub fn is_writable(dir: &Path) -> bool {
    fs::create_dir_all(dir).is_ok() && tempfile::NamedTempFile::new_in(dir).is_ok()
}

fn fallback_dir() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    local.join("Slingshot")
}

/// Grundordner bestimmen: <exe-Ordner>\data, wenn beschreibbar.
pub fn base_dir(exe_dir: &Path) -> (PathBuf, bool) {
    let preferred = exe_dir.join("data");
    if is_writable(&preferred) {
        (preferred, false)
    } else {
        (fallback_dir(), true)
    }
}

pub fn resolve(exe_dir: &Path) -> DataDir {
    let (base, fallback) = base_dir(exe_dir);
    resolve_in(base, fallback)
}

pub fn resolve_in(base: PathBuf, fallback: bool) -> DataDir {
    let _ = fs::create_dir_all(&base);
    if let Ok(text) = fs::read_to_string(base.join(REDIRECT_FILE)) {
        let custom = PathBuf::from(text.trim());
        if !text.trim().is_empty() && is_writable(&custom) {
            return DataDir { path: custom, base, fallback, custom: true };
        }
    }
    DataDir { path: base.clone(), base, fallback, custom: false }
}

/// Eigenen Datenordner setzen (None oder leer = zurück zum Standard).
pub fn set_custom(base: &Path, path: Option<&str>) -> Result<(), String> {
    switch_custom(base, false, path, |_| Ok(())).map(|_| ())
}

/// Erst die Zieldaten vorbereiten, dann die Umleitung in einem Schritt ersetzen oder entfernen.
pub fn switch_custom(
    base: &Path,
    fallback: bool,
    path: Option<&str>,
    prepare: impl FnOnce(&DataDir) -> Result<(), String>,
) -> Result<DataDir, String> {
    let custom = path.map(str::trim).filter(|p| !p.is_empty());
    let dir = custom.map(Path::new).unwrap_or(base);
    if custom.is_some() && !dir.is_absolute() {
        return Err("Bitte einen vollständigen Pfad angeben (z. B. D:\\SuL-Daten).".into());
    }
    if !is_writable(dir) {
        return Err(format!("In den Ordner {} kann nicht geschrieben werden.", dir.display()));
    }
    let new = DataDir { path: dir.to_owned(), base: base.to_owned(), fallback, custom: custom.is_some() };
    prepare(&new)?;

    let redirect = base.join(REDIRECT_FILE);
    if let Some(p) = custom {
        fsutil::write_atomic(&redirect, p.as_bytes())
            .map_err(|e| format!("Umleitung kann nicht gespeichert werden: {e}"))?;
    } else if let Err(e) = fs::remove_file(&redirect) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("Umleitung kann nicht entfernt werden: {e}"));
        }
    }
    Ok(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_keeps_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let probe = tmp.path().join(format!(".slingshot-schreibtest-{}", std::process::id()));
        fs::write(&probe, b"fremd").unwrap();
        assert!(is_writable(tmp.path()));
        assert_eq!(fs::read(probe).unwrap(), b"fremd");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn redirect_changes_only_after_preparation() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("data");
        let old = tmp.path().join("alt");
        let target = tmp.path().join("neu");
        set_custom(&base, Some(&old.to_string_lossy())).unwrap();
        for path in [target.to_str(), None] {
            let result = switch_custom(&base, true, path, |new| {
                assert!(new.path.is_dir() && new.fallback);
                assert_eq!(&new.path, if path.is_some() { &target } else { &base });
                assert_eq!(resolve_in(base.clone(), true).path, old);
                // Ein gleichnamiger Ordner blockiert das Ersetzen von state.json.
                fs::create_dir(new.state_file()).unwrap();
                fsutil::write_atomic(&new.state_file(), b"{}")
            });
            assert!(result.unwrap_err().contains("state.json"));
            assert_eq!(resolve_in(base.clone(), true).path, old);
        }
        fs::remove_dir(target.join("state.json")).unwrap();
        let new = switch_custom(&base, true, target.to_str(), |new| {
            fsutil::write_atomic(&new.state_file(), b"{}")
        }).unwrap();
        assert_eq!(resolve_in(base, true).path, target);
        assert!(new.state_file().is_file());
    }

    #[test]
    fn redirect_and_back() {
        let tmp = tempfile::tempdir().unwrap();
        let exe_dir = tmp.path().join("app");
        let d = resolve(&exe_dir);
        assert_eq!(d.path, exe_dir.join("data"));
        assert!(!d.fallback && !d.custom);

        let custom = tmp.path().join("eigen");
        set_custom(&d.base, Some(&custom.to_string_lossy())).unwrap();
        let d2 = resolve(&exe_dir);
        assert_eq!(d2.path, custom);
        assert!(d2.custom);
        assert_eq!(d2.settings_file(), custom.join("settings.json"));

        assert!(set_custom(&d.base, Some("relativ")).is_err());
        set_custom(&d.base, None).unwrap();
        assert_eq!(resolve(&exe_dir).path, exe_dir.join("data"));
    }
}
