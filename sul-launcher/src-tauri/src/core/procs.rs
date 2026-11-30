//! Prozesse: fensterlos starten, laufende Programme prüfen.
use std::process::Command;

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

/// Läuft ein Prozess mit diesem Dateinamen (z. B. "steam.exe")?
pub fn is_running(image: &str) -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("IMAGENAME eq {image}"), "/FO", "CSV", "/NH"]);
    no_window(&mut cmd);
    match cmd.output() {
        Ok(out) => tasklist_contains(&String::from_utf8_lossy(&out.stdout), image),
        Err(_) => false,
    }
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
