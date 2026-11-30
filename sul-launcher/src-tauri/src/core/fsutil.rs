//! Kleine Datei-Hilfen.
use std::fs;
use std::io::Write;
use std::path::Path;

/// Schreibt eine Datei über eine temporäre Datei und benennt sie dann um, damit nie eine halbe Datei liegen bleibt.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", parent.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    {
        let mut f = fs::File::create(&tmp)
            .map_err(|e| format!("Datei {} kann nicht geschrieben werden: {e}", tmp.display()))?;
        f.write_all(bytes)
            .map_err(|e| format!("Datei {} kann nicht geschrieben werden: {e}", tmp.display()))?;
        f.sync_all().ok();
    }
    fs::rename(&tmp, path).map_err(|e| format!("Datei {} kann nicht ersetzt werden: {e}", path.display()))
}

/// Größe aller Dateien unter einem Ordner (0, wenn er fehlt).
pub fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

pub fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Datum als "TT.MM.JJJJ" (lokale Zeit), leer bei 0.
pub fn format_date(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    match chrono::DateTime::from_timestamp(unix, 0) {
        Some(t) => t.with_timezone(&chrono::Local).format("%d.%m.%Y").to_string(),
        None => String::new(),
    }
}

/// Datum und Uhrzeit als "TT.MM.JJJJ HH:MM" (lokale Zeit), leer bei 0.
pub fn format_date_time(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    match chrono::DateTime::from_timestamp(unix, 0) {
        Some(t) => t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_size() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a").join("b.txt");
        write_atomic(&file, b"hallo").unwrap();
        write_atomic(&file, b"hallo welt").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "hallo welt");
        assert_eq!(dir_size(dir.path()), 10);
        assert_eq!(dir_size(&dir.path().join("fehlt")), 0);
    }
}
