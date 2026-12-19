//! Kleine Datei-Hilfen.
use std::fs;
use std::io::Write;
use std::path::Path;

/// Schreibt eine Datei über eine temporäre Datei und benennt sie dann um, damit nie eine halbe Datei liegen bleibt.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", parent.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Temporäre Datei in {} kann nicht angelegt werden: {e}", parent.display()))?;
    tmp.write_all(bytes).and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| format!("Datei {} kann nicht geschrieben werden: {e}", path.display()))?;
    tmp.persist(path).map_err(|e| format!("Datei {} kann nicht ersetzt werden: {e}", path.display()))?;
    Ok(())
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

    #[test]
    fn atomic_write_leaves_other_files_alone_and_cleans_up_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("a.tmp");
        fs::write(&other, b"fremd").unwrap();
        let target = dir.path().join("a");
        write_atomic(&target, b"neu").unwrap();
        assert_eq!(fs::read(other).unwrap(), b"fremd");
        let blocked = dir.path().join("ordner");
        fs::create_dir(&blocked).unwrap();
        assert!(write_atomic(&blocked, b"x").is_err());
        assert!(blocked.is_dir());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
