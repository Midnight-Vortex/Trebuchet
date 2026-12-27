//! Onager Voice (Fassung "Slingshot Onager"): Onager finden, vor dem Spiel starten und beim Beitreten verbinden.
//! Onager meldet sich selbst mit Discord an und kennt seinen Server; Slingshot startet es nur und reicht auf Wunsch
//! einen Verbindungslink (onager://Server/Kanal) weiter. Läuft Onager schon, nimmt der Starter von Onager den Link
//! entgegen, holt das offene Fenster nach vorn und fragt dort vor dem Kanalwechsel nach.
use super::{procs, teamspeak};
use std::path::{Path, PathBuf};

/// Der Starter von Onager (registriert das Protokoll onager://).
pub const STARTER_EXE: &str = "Onager.exe";
/// Das eigentliche Programm, das der Starter überwacht.
pub const APP_EXE: &str = "onager-app.exe";
/// Längster Link, den der Starter von Onager annimmt.
const LINK_MAX: usize = 512;

/// Wo Onager installiert ist: Protokoll onager:// (wie es die Einrichtung von Onager einträgt), sonst der
/// Standardordner %LOCALAPPDATA%\Onager.
pub fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    if let Some(exe) = registry::protocol_command().as_deref().and_then(teamspeak::exe_from_command) {
        out.push(exe);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(local).join("Onager").join(STARTER_EXE));
    }
    out
}

/// Das erste vorhandene Onager.exe aus den Kandidaten.
pub fn pick(candidates: &[PathBuf]) -> Result<PathBuf, String> {
    candidates
        .iter()
        .find(|p| p.is_file() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(STARTER_EXE)))
        .cloned()
        .ok_or_else(|| "Onager ist auf diesem PC nicht installiert.".to_string())
}

/// Sucht Onager auf diesem Rechner.
pub fn detect() -> Result<PathBuf, String> {
    pick(&candidates())
}

pub fn is_running() -> bool {
    procs::is_running(APP_EXE) || procs::is_running(STARTER_EXE)
}

/// Prüft einen Verbindungslink nach denselben Regeln wie der Starter von Onager: onager://Host[/Kanal][?kanal=Name],
/// ohne Benutzername, Leer- und Steuerzeichen oder Anführungszeichen, höchstens 512 Zeichen. Leer = kein Link.
pub fn clean_link(link: &str) -> Result<Option<String>, String> {
    let link = link.trim();
    if link.is_empty() {
        return Ok(None);
    }
    let host_ok = link.strip_prefix("onager://").is_some_and(|ziel| {
        let host = ziel.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains('@')
    });
    let chars_ok = link.chars().count() <= LINK_MAX
        && !link.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\' | '<' | '>'));
    if host_ok && chars_ok {
        Ok(Some(link.to_string()))
    } else {
        Err("Der Onager-Link muss mit onager:// beginnen, zum Beispiel onager://voice.example.de/5.".into())
    }
}

/// Startet Onager über die Windows-Shell, wie per Doppelklick, optional mit Verbindungslink. Wartet nicht.
pub fn start(exe: &Path, link: Option<&str>) -> Result<(), String> {
    if !exe.is_file() {
        return Err(format!("{} wurde nicht gefunden", exe.display()));
    }
    teamspeak::shell_open(exe, link, exe.parent())
}

#[cfg(windows)]
mod registry {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    /// Befehl, den Windows für onager://-Links ausführt ("C:\...\Onager.exe" "%1").
    pub fn protocol_command() -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Classes\onager\shell\open\command").ok()?.get_value("").ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_follow_the_onager_rules() {
        assert_eq!(clean_link("  ").unwrap(), None);
        assert_eq!(clean_link(" onager://voice.example.de/5 ").unwrap().as_deref(), Some("onager://voice.example.de/5"));
        assert!(clean_link("onager://voice.example.de:9/?kanal=Kleine%20Halle").unwrap().is_some());
        for bad in ["https://voice.example.de/5", "onager://", "onager:///5", "onager://x:y@host/4", "onager://a b", "onager://a\"b"] {
            assert!(clean_link(bad).is_err(), "{bad}");
        }
        assert!(clean_link(&format!("onager://{}", "a".repeat(LINK_MAX))).is_err());
    }

    #[test]
    fn pick_takes_the_first_existing_starter() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tmp.path().join("anderes.exe");
        std::fs::write(&other, b"x").unwrap();
        let exe = tmp.path().join("Onager").join(STARTER_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        let missing = tmp.path().join("fehlt").join(STARTER_EXE);
        assert_eq!(pick(&[missing.clone(), other, exe.clone()]).unwrap(), exe);
        assert!(pick(&[missing]).unwrap_err().contains("nicht installiert"));
    }
}
