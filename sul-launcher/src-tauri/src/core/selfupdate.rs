//! Selbst-Update: sucht im Download-Ordner des Projekts (Verzeichnisanzeige des Webservers) das neueste Setup,
//! lädt es nach Zustimmung des Spielers herunter und startet es. Die Version steht im Dateinamen
//! ("Slingshot - SuL Launcher_0.3.0_x64-setup.exe").
use super::{http, teamspeak};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const LISTING_MAX_BYTES: u64 = 512 * 1024;
/// Ein Setup ist rund 5 MB groß; alles weit darüber oder darunter ist kein Setup.
const SETUP_MIN_BYTES: u64 = 1024 * 1024;
const SETUP_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Nur das Setup dieser Fassung für 64-Bit-Windows zählt: "Slingshot Ballista - SuL Launcher_<Version>_x64-setup.exe". So
/// aktualisiert sich die Ballista-Fassung nie auf die TeamSpeak-Fassung und umgekehrt.
const SETUP_PREFIX: &str = "slingshot ballista - sul launcher_";
const SETUP_SUFFIX: &str = "_x64-setup.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    /// Dateiname auf dem Server (dekodiert).
    pub file: String,
    pub url: String,
}

/// Version aus dem Namen eines Slingshot-Setups: "Slingshot - SuL Launcher_0.3.0_x64-setup.exe" -> "0.3.0". Die Version
/// muss aus zwei bis vier Zahlen mit Punkten bestehen (keine Vorabfassungen, keine anderen Dateien).
pub fn version_of(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if !lower.starts_with(SETUP_PREFIX) || !lower.ends_with(SETUP_SUFFIX) {
        return None;
    }
    let version = name.get(SETUP_PREFIX.len()..name.len() - SETUP_SUFFIX.len())?;
    let parts: Vec<&str> = version.split('.').collect();
    let ok = (2..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| version.to_string())
}

fn percent_decode(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Ist a neuer als b (zahlenweise)?
fn newer(a: &str, b: &str) -> bool {
    !teamspeak::version_at_least(b, a)
}

/// Sucht in der Verzeichnisanzeige das Setup mit der höchsten Version, die neuer als current ist. Es zählen nur
/// Links auf Dateien direkt in diesem Ordner (kein Pfad, keine fremde Adresse).
pub fn find_update(html: &str, base_url: &str, current: &str) -> Option<Update> {
    let base = if base_url.ends_with('/') { base_url.to_string() } else { format!("{base_url}/") };
    let mut best: Option<Update> = None;
    for part in html.split("href=\"").skip(1) {
        let Some(href) = part.split('"').next() else { continue };
        let href = href.replace("&amp;", "&");
        if href.is_empty() || href.contains(['/', '\\', '?', '#', ':', '&']) {
            continue;
        }
        let Some(file) = percent_decode(&href) else { continue };
        if file.contains(['/', '\\']) {
            continue;
        }
        let Some(version) = version_of(&file) else { continue };
        if !newer(&version, current) || best.as_ref().is_some_and(|b| !newer(&version, &b.version)) {
            continue;
        }
        best = Some(Update { version, file, url: format!("{base}{href}") });
    }
    best
}

/// Fragt den Download-Ordner ab. Ok(None) = keine neuere Fassung.
pub fn check(base_url: &str, current: &str) -> Result<Option<Update>, String> {
    let base_url = base_url.trim();
    if !base_url.starts_with("https://") {
        return Err("Für Updates ist keine sichere Adresse hinterlegt.".into());
    }
    let html = http::get_text(base_url, LISTING_MAX_BYTES)?;
    Ok(find_update(&html, base_url, current))
}

/// Lädt das Setup nach dir (über .part). Geprüft werden Größe und der Kopf einer Windows-Programmdatei; eine
/// Prüfsumme veröffentlicht der Server nicht, die Echtheit hängt an der HTTPS-Verbindung zum Projekt-Server.
pub fn download(update: &Update, dir: &Path, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, String> {
    if !update.url.starts_with("https://") {
        return Err("Das Update hat keine sichere Adresse.".into());
    }
    fs::create_dir_all(dir).map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", dir.display()))?;
    let dest = dir.join(format!("Slingshot-{}-setup.exe", update.version));
    let part = dir.join(format!("Slingshot-{}-setup.exe.part", update.version));
    let resp = http::get(&update.url)?;
    let total = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    if total > SETUP_MAX_BYTES {
        return Err("Das Update ist unerwartet groß und wurde nicht geladen.".into());
    }
    let result = (|| -> Result<(), String> {
        let mut reader = resp.into_reader().take(SETUP_MAX_BYTES + 1);
        let mut f = fs::File::create(&part).map_err(|e| format!("{} kann nicht geschrieben werden: {e}", part.display()))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        let mut head = Vec::new();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("Abgebrochen.".into());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("Download abgebrochen: {e}"))?;
            if n == 0 {
                break;
            }
            if head.len() < 2 {
                head.extend_from_slice(&buf[..n.min(2 - head.len())]);
            }
            done += n as u64;
            if done > SETUP_MAX_BYTES {
                return Err("Das Update ist unerwartet groß und wurde verworfen.".into());
            }
            f.write_all(&buf[..n]).map_err(|e| format!("{} kann nicht geschrieben werden: {e}", part.display()))?;
            on_bytes(done, total);
        }
        if (total > 0 && done != total) || done < SETUP_MIN_BYTES {
            return Err(format!("Das Update ist unvollständig ({done} Bytes) und wurde verworfen."));
        }
        if head != b"MZ" {
            return Err("Die geladene Datei ist kein Windows-Setup und wurde verworfen.".into());
        }
        f.sync_all().ok();
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = fs::remove_file(&dest);
            fs::rename(&part, &dest).map_err(|e| format!("{} kann nicht angelegt werden: {e}", dest.display()))?;
            Ok(dest)
        }
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

/// Schalter des Tauri-NSIS-Setups für ein Update über die bestehende Installation: /P = ohne Seiten (nur
/// Fortschritt), /UPDATE = nichts deinstallieren, Ordner, Verknüpfungen und Daten bleiben, /R = danach neu starten.
pub const SETUP_ARGS: &str = "/P /UPDATE /R";

/// Startet das Setup als Update über die bestehende Installation.
pub fn run_setup(path: &Path) -> Result<(), String> {
    teamspeak::shell_open(path, Some(SETUP_ARGS), path.parent())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = r#"<a href="?C=N;O=D">Name</a> <a href="/slingshot/">Parent Directory</a>
        <a href="Slingshot%20Ballista%20-%20SuL%20Launcher_0.2.0_x64-setup.exe">Slingshot Ballista - SuL Launcher_0.2.0_x64-setup.exe</a>
        <a href="Slingshot%20Ballista%20-%20SuL%20Launcher_0.10.1_x64-setup.exe">x</a>
        <a href="Slingshot%20Ballista%20-%20SuL%20Launcher_0.9.0_x64-setup.exe">x</a>
        <a href="https://evil.example/Slingshot_9.9.9_x64-setup.exe">x</a>
        <a href="Other%20Tool_9.9.6_x64-setup.exe">x</a>
        <a href="SlingshotTools_9.9.5_x64-setup.exe">x</a>
        <a href="Slingshot%20Ballista%20-%20SuL%20Launcher_9.9.4-beta_x64-setup.exe">x</a>
        <a href="../Slingshot_9.9.8_x64-setup.exe">x</a>
        <a href="notes_9.9.7.txt">x</a>"#;

    #[test]
    fn versions_from_names() {
        assert_eq!(version_of("Slingshot Ballista - SuL Launcher_0.3.0_x64-setup.exe").as_deref(), Some("0.3.0"));
        assert_eq!(version_of("slingshot ballista - sul launcher_1.2_x64-setup.exe").as_deref(), Some("1.2"));
        for bad in [
            "Slingshot_1.2.3_x64-setup.exe",
            "SlingshotTools_99.0.0_x64-setup.exe",
            "Slingshot - SuL Launcher_9.0.0_x64-setup.exe",
            "Slingshot Ballista - SuL Launcher_x_1.2.3_x64-setup.exe",
            "Slingshot Ballista - SuL Launcher_1.2.3_arm64-setup.exe",
            "Slingshot Ballista - SuL Launcher_1.2.3-beta_x64-setup.exe",
            "Slingshot Ballista - SuL Launcher_1_x64-setup.exe",
            "Slingshot Ballista - SuL Launcher_1..2_x64-setup.exe",
            "Slingshot Ballista - SuL Launcher__x64-setup.exe","a_1.2_b_10.20.30.exe", "setup x64.exe", "Other_1.2.3_x64-setup.exe", "Slingshot_1.2.3_arm64-setup.exe", "Slingshot_1.2.3-beta_x64-setup.exe", "Slingshot_1_x64-setup.exe", "Slingshot_1..2_x64-setup.exe", "Slingshot_x64-setup.exe"] {
            assert_eq!(version_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn picks_highest_newer_setup_in_this_folder_only() {
        let base = "https://example.org/slingshot/download";
        let u = find_update(LISTING, base, "0.3.0").unwrap();
        assert_eq!(u.version, "0.10.1");
        assert_eq!(u.file, "Slingshot Ballista - SuL Launcher_0.10.1_x64-setup.exe");
        assert_eq!(u.url, "https://example.org/slingshot/download/Slingshot%20Ballista%20-%20SuL%20Launcher_0.10.1_x64-setup.exe");
        assert_eq!(find_update(LISTING, base, "0.10.1"), None);
        assert_eq!(find_update(LISTING, base, "1.0.0"), None);
        assert_eq!(find_update("", base, "0.1.0"), None);
    }

    #[test]
    fn insecure_address_is_refused() {
        assert!(check("http://example.org/download/", "0.1.0").is_err());
        assert!(check("", "0.1.0").is_err());
    }

    /// Gegen den Server des Projekts: cargo test --lib live_selfupdate -- --ignored --nocapture
    /// Lädt das neueste Setup in einen Temp-Ordner, startet es aber nicht.
    #[test]
    #[ignore]
    fn live_selfupdate() {
        let url = crate::core::config::Defaults::embedded().launcher_update_url;
        let update = check(&url, "0.0.1").unwrap().expect("auf dem Server liegt kein Setup");
        println!("gefunden: {} ({})", update.version, update.file);
        let tmp = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let mut last = (0, 0);
        let path = download(&update, tmp.path(), &cancel, &mut |d, t| last = (d, t)).unwrap();
        println!("geladen: {} Bytes von {}", last.0, last.1);
        assert_eq!(fs::metadata(&path).unwrap().len(), last.0);
        assert!(last.0 > SETUP_MIN_BYTES);
    }
}
