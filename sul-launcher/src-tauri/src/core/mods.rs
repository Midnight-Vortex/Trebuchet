//! C: Mod-Dateien auflösen und entscheiden, was neu geladen werden muss.
use crate::core::state::State;
use crate::core::workshop::ModDetails;
use std::fs;
use std::path::{Path, PathBuf};

/// <mods>\steamapps\workshop\content\440900
pub fn content_dir(mods_root: &Path) -> PathBuf {
    mods_root.join("steamapps").join("workshop").join("content").join("440900")
}

/// <mods>\steamapps\workshop\downloads\440900 (laufende Downloads)
pub fn downloads_dir(mods_root: &Path) -> PathBuf {
    mods_root.join("steamapps").join("workshop").join("downloads").join("440900")
}

fn files_sorted(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    files
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.extension().map(|e| e.eq_ignore_ascii_case(ext)).unwrap_or(false)
}

/// Wie Trebuchet: erste *.pak; sonst, wenn *.ucas und *.utoc da sind, die erste Datei des Ordners.
pub fn resolve_mod_file(folder: &Path) -> Option<PathBuf> {
    let files = files_sorted(folder);
    if let Some(pak) = files.iter().find(|p| has_ext(p, "pak")) {
        return Some(pak.clone());
    }
    let io_store = files.iter().any(|p| has_ext(p, "ucas")) && files.iter().any(|p| has_ext(p, "utoc"));
    if io_store {
        files.into_iter().next()
    } else {
        None
    }
}

/// Markierung "Download läuft/unvollständig": <content>\<id>.incomplete neben dem Mod-Ordner.
///
/// Warum eine Markierung statt Laden in einen Nebenordner mit anschließendem Verschieben: Beide Download-Wege
/// schreiben direkt in den Mod-Ordner (steamcmd sowieso, steamroom ersetzt jede Datei einzeln atomar und nutzt
/// unveränderte Teile der vorhandenen Datei weiter). Ein Nebenordner bräuchte bei 1-GB-Mods doppelten Platz und
/// verlöre das Nachladen nur geänderter Teile. Die Markierung wird vor dem Download angelegt und erst nach Erfolg
/// gelöscht; nach Abbruch, Fehler oder Absturz bleibt sie liegen, die Mod gilt dann als "muss geladen werden" und
/// kommt nicht in die modlist.txt. Sie liegt außerhalb des Mod-Ordners, damit kein Download-Weg sie anfasst.
pub fn incomplete_marker(content: &Path, id: &str) -> PathBuf {
    content.join(format!("{id}.incomplete"))
}

pub fn is_incomplete(content: &Path, id: &str) -> bool {
    incomplete_marker(content, id).exists()
}

pub fn mark_incomplete(content: &Path, id: &str) -> Result<(), String> {
    fs::create_dir_all(content).map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", content.display()))?;
    fs::write(incomplete_marker(content, id), b"Download dieser Mod ist nicht abgeschlossen.\r\n")
        .map_err(|e| format!("Markierung für Mod {id} kann nicht geschrieben werden: {e}"))
}

pub fn clear_incomplete(content: &Path, id: &str) {
    let _ = fs::remove_file(incomplete_marker(content, id));
}

/// Die Mod-Datei, wenn die Mod vollständig geladen ist (keine Markierung "unvollständig").
pub fn usable_mod_file(content: &Path, id: &str) -> Option<PathBuf> {
    if is_incomplete(content, id) {
        return None;
    }
    resolve_mod_file(&content.join(id))
}

/// Muss die Mod geladen werden? Ja, wenn keine Datei da ist, der letzte Download unvollständig blieb, kein Stand
/// gemerkt ist, der Workshop neuer ist oder der Workshop ein anderes Manifest meldet (auch bei gleichem Zeitstempel).
pub fn needs_update(id: &str, details: Option<&ModDetails>, state: &State, content: &Path) -> bool {
    if usable_mod_file(content, id).is_none() {
        return true;
    }
    match (state.mods.get(id), details) {
        (None, _) => true,
        (Some(s), Some(d)) => {
            d.time_updated > s.time_updated || (d.manifest_id != 0 && s.manifest_id != 0 && d.manifest_id != s.manifest_id)
        }
        (Some(_), None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::state::ModState;

    #[test]
    fn resolves_pak_or_io_store() {
        let dir = tempfile::tempdir().unwrap();
        let m = dir.path().join("1");
        fs::create_dir_all(&m).unwrap();
        assert_eq!(resolve_mod_file(&m), None);
        assert_eq!(resolve_mod_file(&dir.path().join("fehlt")), None);

        fs::write(m.join("b.ucas"), b"").unwrap();
        assert_eq!(resolve_mod_file(&m), None);
        fs::write(m.join("c.utoc"), b"").unwrap();
        fs::write(m.join("a.sig"), b"").unwrap();
        assert_eq!(resolve_mod_file(&m), Some(m.join("a.sig")));
        fs::write(m.join("z.PAK"), b"").unwrap();
        assert_eq!(resolve_mod_file(&m), Some(m.join("z.PAK")));
    }

    #[test]
    fn decides_updates() {
        let dir = tempfile::tempdir().unwrap();
        let content = dir.path();
        let mut state = State::default();
        let d = ModDetails { id: "5".into(), time_updated: 100, ..Default::default() };
        assert!(needs_update("5", Some(&d), &state, content));

        fs::create_dir_all(content.join("5")).unwrap();
        fs::write(content.join("5").join("m.pak"), b"").unwrap();
        assert!(needs_update("5", Some(&d), &state, content), "ohne gemerkten Stand");

        state.mods.insert("5".into(), ModState { time_updated: 100, ..Default::default() });
        assert!(!needs_update("5", Some(&d), &state, content));
        assert!(!needs_update("5", None, &state, content));
        let newer = ModDetails { time_updated: 101, ..d };
        assert!(needs_update("5", Some(&newer), &state, content));
    }

    #[test]
    fn incomplete_download_is_never_valid() {
        let dir = tempfile::tempdir().unwrap();
        let content = dir.path();
        fs::create_dir_all(content.join("7")).unwrap();
        fs::write(content.join("7").join("m.pak"), b"halb").unwrap();
        let mut state = State::default();
        state.mods.insert("7".into(), ModState { time_updated: 100, ..Default::default() });
        let d = ModDetails { id: "7".into(), time_updated: 100, ..Default::default() };
        assert!(!needs_update("7", Some(&d), &state, content));

        mark_incomplete(content, "7").unwrap();
        assert!(is_incomplete(content, "7"));
        assert_eq!(usable_mod_file(content, "7"), None, "nicht in die modlist.txt");
        assert!(needs_update("7", Some(&d), &state, content));
        assert!(needs_update("7", None, &state, content), "auch ohne Workshop-Details");
        // Die Markierung liegt neben dem Mod-Ordner und wird nie selbst als Mod-Datei erkannt.
        assert_eq!(resolve_mod_file(&content.join("7")), Some(content.join("7").join("m.pak")));

        clear_incomplete(content, "7");
        assert_eq!(usable_mod_file(content, "7"), Some(content.join("7").join("m.pak")));
        assert!(!needs_update("7", Some(&d), &state, content));
    }
}
