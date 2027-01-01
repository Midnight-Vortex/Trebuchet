//! Einstellungen (settings.json im Datenordner) und eingebettete Vorgaben (defaults.json).
use crate::core::fsutil;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConnection {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub password: String,
}

impl Default for ServerConnection {
    fn default() -> Self {
        Self { name: String::new(), address: String::new(), port: 7777, password: String::new() }
    }
}

impl ServerConnection {
    pub fn is_set(&self) -> bool {
        !self.address.trim().is_empty()
    }
}

/// Weg, über den die Mods aus dem Workshop geladen werden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadBackend {
    /// Eingebaut (Bibliothek steamroom, im eigenen Prozess, anonym).
    #[default]
    Steamroom,
    /// steamcmd von Valve (Ausweichweg).
    Steamcmd,
}

/// Unbekannte oder fehlerhafte Werte ergeben den Standard, statt die ganzen Einstellungen unlesbar zu machen.
fn lenient_backend<'de, D: serde::Deserializer<'de>>(d: D) -> Result<DownloadBackend, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v.as_str().map(|s| s.trim().to_ascii_lowercase()) {
        Some(s) if s == "steamcmd" => DownloadBackend::Steamcmd,
        _ => DownloadBackend::Steamroom,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Name des Charakters; mit ihm meldet sich TeamSpeak beim Beitreten an. Leer = noch nicht gefragt.
    pub character_name: String,
    /// Leer = automatisch erkennen.
    pub game_dir: String,
    // Die Quelle der Modliste ist keine Einstellung mehr: fest eingebaut, siehe core::source. Ein "source_url" aus
    // älteren settings.json wird ignoriert und beim nächsten Speichern entfernt.
    pub server: ServerConnection,
    pub mount_mods_in_place: bool,
    pub battleye: bool,
    #[serde(deserialize_with = "lenient_backend")]
    pub download_backend: DownloadBackend,
    /// TeamSpeak-Anbindung (Plugin, Start, Verbinden). Aus = nichts davon, keine Hinweise.
    pub ts_enabled: bool,
    /// TeamSpeak vor dem Spielstart starten, wenn es nicht läuft.
    pub ts_autostart: bool,
    /// Dabei mit dem Server des Projekts verbinden.
    pub ts_autoconnect: bool,
    /// Installationsordner von TeamSpeak 3, leer = automatisch erkennen.
    pub ts_dir: String,
    /// Ballista-Anbindung (statt TeamSpeak in dieser Fassung). Aus = Ballista wird weder gestartet noch erwähnt.
    pub ballista_enabled: bool,
    /// Ballista vor dem Spielstart starten, wenn es nicht läuft.
    pub ballista_autostart: bool,
    /// Optionaler Verbindungslink (ballista://Server/Kanal) für "Beitreten"; leer = Ballista verbindet sich selbst.
    pub ballista_link: String,
}

impl Default for Settings {
    fn default() -> Self {
        let d = Defaults::embedded();
        Self {
            character_name: String::new(),
            game_dir: String::new(),
            server: ServerConnection { name: d.server_name, address: d.server_address, port: d.server_port, password: String::new() },
            mount_mods_in_place: true,
            battleye: false,
            download_backend: DownloadBackend::Steamroom,
            ts_enabled: true,
            ts_autostart: true,
            ts_autoconnect: true,
            ts_dir: String::new(),
            ballista_enabled: true,
            ballista_autostart: true,
            ballista_link: String::new(),
        }
    }
}

/// TeamSpeak erlaubt Namen von 3 bis 30 Zeichen.
pub const NAME_MIN: usize = 3;
pub const NAME_MAX: usize = 30;

/// Prüft und säubert den Charakternamen (Leerzeichen am Rand weg). Leer ist erlaubt und heißt "kein Name".
pub fn clean_character_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(String::new());
    }
    let len = name.chars().count();
    if !(NAME_MIN..=NAME_MAX).contains(&len) {
        return Err(format!("Der Charaktername muss {NAME_MIN} bis {NAME_MAX} Zeichen lang sein."));
    }
    if name.chars().any(char::is_control) {
        return Err("Der Charaktername enthält ungültige Zeichen.".into());
    }
    Ok(name.to_string())
}

/// Vorgaben des Projekts, fest in die Exe eingebaut.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub server_name: String,
    pub server_address: String,
    pub server_port: u16,
    pub discord_url: String,
    pub website_url: String,
    /// Ordner mit den Setups von Slingshot (Verzeichnisanzeige), leer = keine Update-Suche.
    pub launcher_update_url: String,
    /// TeamSpeak-Server (Adresse oder Kurzname) für ts3server://, leer = nicht verbinden.
    pub ts3_server: String,
    /// Plugin-Paket (.ts3_plugin), leer = kein Plugin.
    pub ts3_plugin_url: String,
    /// Offizieller Installer von TeamSpeak 3 mit Größe und SHA-256; leer = kein Installationsangebot.
    pub ts3_installer_url: String,
    pub ts3_installer_sha256: String,
    pub ts3_installer_size: u64,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            server_name: String::new(),
            server_address: String::new(),
            server_port: 7777,
            discord_url: String::new(),
            website_url: String::new(),
            launcher_update_url: String::new(),
            ts3_server: String::new(),
            ts3_plugin_url: String::new(),
            ts3_installer_url: String::new(),
            ts3_installer_sha256: String::new(),
            ts3_installer_size: 0,
        }
    }
}

impl Defaults {
    pub fn embedded() -> Self {
        serde_json::from_str(include_str!("../../defaults.json")).unwrap_or_default()
    }
}

/// Lädt die Einstellungen. Fehlt die Datei, gelten die Vorgaben. Ist sie kaputt, gelten die Vorgaben und eine Meldung.
pub fn load(path: &Path) -> (Settings, Option<String>) {
    match fs::read_to_string(path) {
        Err(_) => (Settings::default(), None),
        Ok(text) => match serde_json::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(format!("Einstellungen unlesbar ({e}), Vorgaben werden benutzt."))),
        },
    }
}

pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    let text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fsutil::write_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_name_rules() {
        assert_eq!(clean_character_name("  Conan der Große ").unwrap(), "Conan der Große");
        assert_eq!(clean_character_name("   ").unwrap(), "");
        assert!(clean_character_name("ab").is_err());
        assert!(clean_character_name(&"x".repeat(31)).is_err());
        assert!(clean_character_name("ab\ncd").is_err());
        assert_eq!(clean_character_name("äöü").unwrap(), "äöü");
    }

    #[test]
    fn defaults_and_roundtrip() {
        let s = Settings::default();
        assert!(s.mount_mods_in_place);
        assert!(!s.battleye);
        assert_eq!(s.server.port, 7777);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(load(&path).0, s);

        let mut changed = s.clone();
        changed.game_dir = r"D:\Conan".into();
        changed.server.address = "127.0.0.1".into();
        save(&path, &changed).unwrap();
        assert_eq!(load(&path).0, changed);

        fs::write(&path, "{ kaputt").unwrap();
        let (fallback, msg) = load(&path);
        assert_eq!(fallback, Settings::default());
        assert!(msg.is_some());

        // Ältere Datei mit Quelle (früher einstellbar): wird gelesen, die Quelle ignoriert und nicht mehr gespeichert.
        fs::write(&path, r#"{"source_url":"https://example.org/x.json","game_dir":"x"}"#).unwrap();
        let partial = load(&path).0;
        assert_eq!(partial.game_dir, "x");
        let resaved = dir.path().join("neu.json");
        save(&resaved, &partial).unwrap();
        assert!(!fs::read_to_string(&resaved).unwrap().contains("source_url"));
        assert!(partial.mount_mods_in_place);
        assert_eq!(partial.download_backend, DownloadBackend::Steamroom, "alte Datei ohne Feld");
        assert!(partial.ts_enabled && partial.ts_autostart && partial.ts_autoconnect, "alte Datei ohne TeamSpeak-Felder");
        assert!(partial.ts_dir.is_empty());
    }

    #[test]
    fn embedded_defaults_contain_teamspeak() {
        let d = Defaults::embedded();
        assert_eq!(d.ts3_server, "schattenundlicht");
        assert!(d.ts3_plugin_url.starts_with("https://") && d.ts3_plugin_url.ends_with(".ts3_plugin"));
        assert!(d.ts3_installer_url.ends_with(".exe"));
        assert_eq!(d.ts3_installer_sha256.len(), 64);
        assert_eq!(d.ts3_installer_size, 113_041_880);
        let s = Settings { ts_enabled: false, ts_dir: r"D:\TS".into(), ..Default::default() };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        save(&path, &s).unwrap();
        assert_eq!(load(&path).0, s);
    }

    #[test]
    fn download_backend_setting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let s = Settings { download_backend: DownloadBackend::Steamcmd, ..Default::default() };
        save(&path, &s).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(r#""download_backend": "steamcmd""#));
        assert_eq!(load(&path).0.download_backend, DownloadBackend::Steamcmd);

        fs::write(&path, r#"{"download_backend":"unbekannt","battleye":true}"#).unwrap();
        let (odd, msg) = load(&path);
        assert!(msg.is_none());
        assert!(odd.battleye);
        assert_eq!(odd.download_backend, DownloadBackend::Steamroom);
    }
}
