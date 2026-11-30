//! Datenordner: neben der Exe (<exe>\data), sonst %LOCALAPPDATA%\SuL-Launcher, oder ein eigener Ordner.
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
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".schreibtest");
    let ok = fs::write(&probe, b"ok").is_ok();
    let _ = fs::remove_file(&probe);
    ok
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
    let redirect = base.join(REDIRECT_FILE);
    match path.map(str::trim).filter(|p| !p.is_empty()) {
        None => {
            if redirect.exists() {
                fs::remove_file(&redirect).map_err(|e| format!("Umleitung kann nicht entfernt werden: {e}"))?;
            }
            Ok(())
        }
        Some(p) => {
            let dir = PathBuf::from(p);
            if !dir.is_absolute() {
                return Err("Bitte einen vollständigen Pfad angeben (z. B. D:\\SuL-Daten).".into());
            }
            if !is_writable(&dir) {
                return Err(format!("In den Ordner {} kann nicht geschrieben werden.", dir.display()));
            }
            fs::write(&redirect, p).map_err(|e| format!("Umleitung kann nicht gespeichert werden: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
