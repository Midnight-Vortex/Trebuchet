//! D: modlist.txt schreiben und das Spiel starten (Enhanced, wie Trebuchet).
use crate::core::steam_paths::{BATTLEYE_EXE, BIN_DIR, SHIPPING_EXE};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn client_exe(game_dir: &Path, battleye: bool) -> PathBuf {
    game_dir.join(BIN_DIR).join(if battleye { BATTLEYE_EXE } else { SHIPPING_EXE })
}

/// Startargumente wie ClientProfile.GetClientArgs (ohne Log/UseAllCores): -modlist="<pfad>" [-continuesession]
pub fn build_args(modlist_path: &Path, auto_connect: bool) -> String {
    let mut args = format!("-modlist=\"{}\"", modlist_path.display());
    if auto_connect {
        args.push_str(" -continuesession");
    }
    args
}

/// Inhalt von modlist.txt: je Zeile der volle Pfad einer Mod-Datei, Serverreihenfolge, CRLF (wie WriteAllLines).
pub fn modlist_text(files: &[PathBuf]) -> String {
    files.iter().map(|f| format!("{}\r\n", f.display())).collect()
}

pub fn write_modlist(path: &Path, files: &[PathBuf]) -> Result<(), String> {
    crate::core::fsutil::write_atomic(path, modlist_text(files).as_bytes())
}

/// Startet das Spiel. Arbeitsordner ist der Ordner der Exe.
pub fn start_game(game_dir: &Path, battleye: bool, modlist_path: &Path, auto_connect: bool) -> Result<u32, String> {
    let exe = client_exe(game_dir, battleye);
    if !exe.is_file() {
        return Err(format!("Die Spieldatei {} wurde nicht gefunden.", exe.display()));
    }
    let mut cmd = Command::new(&exe);
    cmd.current_dir(exe.parent().unwrap_or(game_dir));
    let args = build_args(modlist_path, auto_connect);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(&args);
    }
    #[cfg(not(windows))]
    {
        cmd.args(args.split(' '));
    }
    let child = cmd.spawn().map_err(|e| format!("Das Spiel kann nicht gestartet werden: {e}"))?;
    Ok(child.id())
}

/// Löscht eine alte modlist.txt nicht, sondern prüft nur, ob alle Dateien noch da sind.
pub fn missing_files(files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter(|f| fs::metadata(f).is_err()).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_and_modlist() {
        let p = Path::new(r"C:\Spiele\SuL Launcher\data\modlist.txt");
        assert_eq!(build_args(p, false), r#"-modlist="C:\Spiele\SuL Launcher\data\modlist.txt""#);
        assert_eq!(build_args(p, true), r#"-modlist="C:\Spiele\SuL Launcher\data\modlist.txt" -continuesession"#);
        assert!(client_exe(Path::new(r"C:\G"), false).ends_with(r"ConanSandbox\Binaries\Win64\ConanSandbox-Win64-Shipping.exe"));
        assert!(client_exe(Path::new(r"C:\G"), true).ends_with(r"ConanSandbox\Binaries\Win64\ConanSandbox_BE.exe"));

        let files = vec![PathBuf::from(r"C:\m\1\a.pak"), PathBuf::from(r"C:\m\2\b.pak")];
        assert_eq!(modlist_text(&files), "C:\\m\\1\\a.pak\r\nC:\\m\\2\\b.pak\r\n");
        assert_eq!(modlist_text(&[]), "");

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("modlist.txt");
        write_modlist(&out, &files).unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), modlist_text(&files));
        assert_eq!(missing_files(&[out.clone(), dir.path().join("x")]), vec![dir.path().join("x")]);
        assert!(start_game(dir.path(), false, &out, false).is_err());
    }
}
