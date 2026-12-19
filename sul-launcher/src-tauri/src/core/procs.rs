//! Prozesse: fensterlos starten, laufende Programme prüfen.
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
pub fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn no_window(_cmd: &mut Command) {}

/// Wertet die CSV-Ausgabe von "tasklist /FO CSV /NH" aus.
pub fn tasklist_contains(output: &str, image: &str) -> bool {
    let needle = format!("\"{}\"", image.to_ascii_lowercase());
    output.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with(&needle))
}

/// Wie lange eine Prozessliste gilt. Die Übersicht fragt mehrere Programme kurz nacheinander ab (Steam, Spiel,
/// TeamSpeak); so startet dafür nur ein tasklist statt eines je Programm.
const SNAPSHOT_TTL: Duration = Duration::from_millis(1500);

static SNAPSHOT: Mutex<Option<(Instant, String)>> = Mutex::new(None);

fn process_list() -> Option<String> {
    let mut guard = SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = guard.as_ref() {
        if at.elapsed() < SNAPSHOT_TTL {
            return Some(list.clone());
        }
    }
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FO", "CSV", "/NH"]);
    no_window(&mut cmd);
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    let list = String::from_utf8_lossy(&out.stdout).into_owned();
    *guard = Some((Instant::now(), list.clone()));
    Some(list)
}

/// Läuft ein Prozess mit diesem Dateinamen (z. B. "steam.exe")?
pub fn is_running(image: &str) -> bool {
    process_list().is_some_and(|list| tasklist_contains(&list, image))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tasklist_output() {
        let out = "\"steam.exe\",\"1234\",\"Console\",\"1\",\"50.000 K\"\r\n";
        assert!(tasklist_contains(out, "Steam.exe"));
        assert!(!tasklist_contains(out, "steamwebhelper.exe"));
        assert!(!tasklist_contains("INFORMATION: Es werden keine Aufgaben mit den angegebenen Kriterien ausgeführt.", "steam.exe"));
    }

    #[test]
    fn system_process_is_found() {
        if cfg!(windows) {
            assert!(is_running("explorer.exe") || is_running("svchost.exe"));
            assert!(!is_running("gibt-es-nicht-4711.exe"));
        }
    }
}
