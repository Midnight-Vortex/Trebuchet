//! Ballista Voice (Fassung "Slingshot Ballista"): Ballista finden, vor dem Spiel starten und beim Beitreten verbinden.
//! Ballista meldet sich selbst mit Discord an und kennt seinen Server; Slingshot startet es nur und reicht auf Wunsch
//! einen Verbindungslink (ballista://Server/Kanal) weiter. Läuft Ballista schon, nimmt der Starter von Ballista den Link
//! entgegen, holt das offene Fenster nach vorn und fragt dort vor dem Kanalwechsel nach.
use super::{procs, teamspeak};
use std::path::{Path, PathBuf};

/// Der Starter von Ballista (registriert das Protokoll ballista://).
pub const STARTER_EXE: &str = "Ballista.exe";
/// Das eigentliche Programm, das der Starter überwacht.
pub const APP_EXE: &str = "ballista-app.exe";
/// Längster Link, den der Starter von Ballista annimmt.
const LINK_MAX: usize = 512;

/// Wo Ballista installiert ist: Protokoll ballista:// (wie es die Einrichtung von Ballista einträgt), sonst der
/// Standardordner %LOCALAPPDATA%\Ballista.
pub fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    if let Some(exe) = registry::protocol_command().as_deref().and_then(teamspeak::exe_from_command) {
        out.push(exe);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push(PathBuf::from(local).join("Ballista").join(STARTER_EXE));
    }
    out
}

/// Das erste vorhandene Ballista.exe aus den Kandidaten.
pub fn pick(candidates: &[PathBuf]) -> Result<PathBuf, String> {
    candidates
        .iter()
        .find(|p| p.is_file() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(STARTER_EXE)))
        .cloned()
        .ok_or_else(|| "Ballista ist auf diesem PC nicht installiert.".to_string())
}

/// Sucht Ballista auf diesem Rechner.
pub fn detect() -> Result<PathBuf, String> {
    pick(&candidates())
}

pub fn is_running() -> bool {
    procs::is_running(APP_EXE) || procs::is_running(STARTER_EXE)
}

/// Prüft einen Verbindungslink nach denselben Regeln wie der Starter von Ballista: ballista://Host[/Kanal][?kanal=Name],
/// ohne Benutzername, Leer- und Steuerzeichen oder Anführungszeichen, höchstens 512 Zeichen. Leer = kein Link.
pub fn clean_link(link: &str) -> Result<Option<String>, String> {
    let link = link.trim();
    if link.is_empty() {
        return Ok(None);
    }
    let host_ok = link.strip_prefix("ballista://").is_some_and(|ziel| {
        let host = ziel.split(['/', '?', '#']).next().unwrap_or_default();
        !host.is_empty() && !host.contains('@')
    });
    let chars_ok = link.chars().count() <= LINK_MAX
        && !link.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\' | '<' | '>'));
    if host_ok && chars_ok {
        Ok(Some(link.to_string()))
    } else {
        Err("Der Ballista-Link muss mit ballista:// beginnen, zum Beispiel ballista://voice.example.de/5.".into())
    }
}

/// Startet Ballista über die Windows-Shell, wie per Doppelklick, optional mit Verbindungslink. Wartet nicht.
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

    /// Befehl, den Windows für ballista://-Links ausführt ("C:\...\Ballista.exe" "%1").
    pub fn protocol_command() -> Option<String> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Classes\ballista\shell\open\command").ok()?.get_value("").ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_follow_the_ballista_rules() {
        assert_eq!(clean_link("  ").unwrap(), None);
        assert_eq!(clean_link(" ballista://voice.example.de/5 ").unwrap().as_deref(), Some("ballista://voice.example.de/5"));
        assert!(clean_link("ballista://voice.example.de:9/?kanal=Kleine%20Halle").unwrap().is_some());
        for bad in ["https://voice.example.de/5", "ballista://", "ballista:///5", "ballista://x:y@host/4", "ballista://a b", "ballista://a\"b"] {
            assert!(clean_link(bad).is_err(), "{bad}");
        }
        assert!(clean_link(&format!("ballista://{}", "a".repeat(LINK_MAX))).is_err());
    }

    #[test]
    fn pick_takes_the_first_existing_starter() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tmp.path().join("anderes.exe");
        std::fs::write(&other, b"x").unwrap();
        let exe = tmp.path().join("Ballista").join(STARTER_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        let missing = tmp.path().join("fehlt").join(STARTER_EXE);
        assert_eq!(pick(&[missing.clone(), other, exe.clone()]).unwrap(), exe);
        assert!(pick(&[missing]).unwrap_err().contains("nicht installiert"));
    }
}
