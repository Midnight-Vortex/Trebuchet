//! Schonende INI-Bearbeitung: nur die betroffenen Zeilen ändern, alles andere (Reihenfolge, Kommentare,
//! doppelte Schlüssel, Kodierung, Zeilenenden) bleibt wie es war.
use crate::core::config::ServerConnection;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone)]
pub struct IniDoc {
    lines: Vec<String>,
    newline: &'static str,
    trailing_newline: bool,
    encoding: Encoding,
}

fn section_name(line: &str) -> Option<&str> {
    let t = line.trim();
    (t.starts_with('[') && t.ends_with(']') && t.len() >= 2).then(|| t[1..t.len() - 1].trim())
}

fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with(';') || t.starts_with('#') || t.starts_with('[') {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

impl IniDoc {
    pub fn parse(text: &str) -> Self {
        // Bei gemischten Zeilenenden bleibt das jeweilige CR an der Zeile.
        let crlf = text.contains("\r\n") && text.split("\r\n").all(|part| !part.contains('\n'));
        let newline = if crlf { "\r\n" } else { "\n" };
        let trailing_newline = text.is_empty() || text.ends_with('\n');
        let body = text.strip_suffix(newline).unwrap_or(text);
        let lines = if text.is_empty() {
            Vec::new()
        } else {
            body.split(newline).map(str::to_owned).collect()
        };
        IniDoc { lines, newline, trailing_newline, encoding: Encoding::Utf8 }
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let (text, encoding) = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
            let (pairs, rest) = bytes[2..].as_chunks::<2>();
            if !rest.is_empty() {
                return Err("unvollständiges UTF-16-Zeichen am Dateiende".into());
            }
            let le = bytes[0] == 0xFF;
            let decode = if le { u16::from_le_bytes } else { u16::from_be_bytes };
            let units: Vec<_> = pairs.iter().copied().map(decode).collect();
            let text = String::from_utf16(&units).map_err(|_| "ungültige UTF-16-Zeichenfolge")?;
            (text, if le { Encoding::Utf16Le } else { Encoding::Utf16Be })
        } else {
            let (body, encoding) = match bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
                Some(rest) => (rest, Encoding::Utf8Bom),
                None => (bytes, Encoding::Utf8),
            };
            let text = std::str::from_utf8(body)
                .map_err(|e| format!("kein gültiges UTF-8 ({e}). Bitte als UTF-8 oder UTF-16 mit BOM speichern."))?;
            (text.to_owned(), encoding)
        };
        if text.contains('\0') {
            return Err("unerwartetes Nullzeichen (möglicherweise UTF-16 ohne BOM)".into());
        }
        let mut doc = Self::parse(&text);
        doc.encoding = encoding;
        Ok(doc)
    }

    fn to_bytes(&self) -> Vec<u8> {
        let text = self.to_text();
        match self.encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
            Encoding::Utf16Le | Encoding::Utf16Be => {
                let encode = if self.encoding == Encoding::Utf16Le { u16::to_le_bytes } else { u16::to_be_bytes };
                std::iter::once(0xFEFF).chain(text.encode_utf16()).flat_map(encode).collect()
            }
        }
    }

    pub fn to_text(&self) -> String {
        let mut s = self.lines.join(self.newline);
        if self.trailing_newline && !self.lines.is_empty() {
            s.push_str(self.newline);
        }
        s
    }

    /// Zeilenbereiche (Kopfzeile, Ende exklusiv) aller Sektionen mit diesem Namen.
    fn sections(&self, name: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.lines.len() {
            if section_name(&self.lines[i]).is_some_and(|n| n.eq_ignore_ascii_case(name)) {
                let mut end = i + 1;
                while end < self.lines.len() && section_name(&self.lines[end]).is_none() {
                    end += 1;
                }
                out.push((i, end));
                i = end;
            } else {
                i += 1;
            }
        }
        out
    }

    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        for (head, end) in self.sections(section) {
            for line in &self.lines[head + 1..end] {
                if key_of(line).is_some_and(|k| k.eq_ignore_ascii_case(key)) {
                    return line.split_once('=').map(|(_, v)| v.trim().to_string());
                }
            }
        }
        None
    }

    /// Setzt key=value. Vorhandene Zeilen des Schlüssels werden ersetzt, sonst kommt eine Zeile ans Ende der ersten
    /// Sektion; fehlt die Sektion, wird sie am Dateiende angelegt.
    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        let new_line = format!("{key}={value}");
        let sections = self.sections(section);
        let mut found = false;
        for &(head, end) in &sections {
            for line in &mut self.lines[head + 1..end] {
                if key_of(line).is_some_and(|k| k.eq_ignore_ascii_case(key)) {
                    if line.split_once('=').is_some_and(|(_, v)| v.trim() != value) {
                        let keep_cr = line.ends_with('\r');
                        line.clone_from(&new_line);
                        if keep_cr {
                            line.push('\r');
                        }
                    }
                    found = true;
                }
            }
        }
        if found {
            return;
        }
        if let Some(&(head, end)) = sections.first() {
            let mut insert = end;
            while insert > head + 1 && self.lines[insert - 1].trim().is_empty() {
                insert -= 1;
            }
            self.lines.insert(insert, new_line);
            return;
        }
        if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
            self.lines.push(String::new());
        }
        self.lines.push(format!("[{section}]"));
        self.lines.push(new_line);
        self.trailing_newline = true;
    }

    /// Entfernt alle Zeilen des Schlüssels; eine dadurch leere Sektion fällt mit weg.
    pub fn remove(&mut self, section: &str, key: &str) -> bool {
        let mut changed = false;
        for (head, end) in self.sections(section).into_iter().rev() {
            let before = end - head;
            let mut kept: Vec<String> = Vec::new();
            for line in &self.lines[head + 1..end] {
                if key_of(line).is_some_and(|k| k.eq_ignore_ascii_case(key)) {
                    changed = true;
                } else {
                    kept.push(line.clone());
                }
            }
            if kept.len() + 1 == before {
                continue;
            }
            let empty = kept.iter().all(|l| l.trim().is_empty());
            let replacement: Vec<String> = if empty {
                // Leerzeilen hinter der Sektion behalten, damit die nächste Sektion abgesetzt bleibt.
                kept
            } else {
                std::iter::once(self.lines[head].clone()).chain(kept).collect()
            };
            self.lines.splice(head..end, replacement);
        }
        changed
    }
}

/// Liest eine INI-Datei; fehlt sie, gibt es ein leeres Dokument.
pub fn load(path: &Path) -> Result<IniDoc, String> {
    match fs::read(path) {
        Ok(bytes) => IniDoc::from_bytes(&bytes).map_err(|e| format!("{} kann nicht gelesen werden: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(IniDoc::parse("")),
        Err(e) => Err(format!("{} kann nicht gelesen werden: {e}", path.display())),
    }
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".sul-backup");
    PathBuf::from(p)
}

/// Legt einmalig eine Kopie *.sul-backup neben die Datei (nur wenn die Datei existiert).
pub fn ensure_backup(path: &Path) -> Result<(), String> {
    let backup = backup_path(path);
    if path.is_file() && !backup.exists() {
        fs::copy(path, &backup).map_err(|e| format!("Sicherung {} kann nicht angelegt werden: {e}", backup.display()))?;
    }
    Ok(())
}

/// Speichert nur, wenn sich der Inhalt geändert hat (vorher Sicherung).
pub fn save_if_changed(path: &Path, doc: &IniDoc) -> Result<bool, String> {
    // Auch beim Speichern Lesefehler melden. Allein eine andere Kodierung ist kein Änderungsgrund.
    if load(path)?.to_text() == doc.to_text() {
        return Ok(false);
    }
    ensure_backup(path)?;
    crate::core::fsutil::write_atomic(path, &doc.to_bytes())?;
    Ok(true)
}

pub const SECTION_SYSTEM_SETTINGS: &str = "SystemSettings";
pub const CVAR_MOUNT_IN_PLACE: &str = "dw.MountModsInPlace";

/// <Spiel>\ConanSandbox\Saved\Config\Windows\<name>.ini (Enhanced)
pub fn user_ini(game_dir: &Path, name: &str) -> PathBuf {
    game_dir.join("ConanSandbox").join("Saved").join("Config").join("Windows").join(format!("{name}.ini"))
}

/// Engine.ini: [SystemSettings] dw.MountModsInPlace=1 (an) bzw. Zeile entfernen (aus).
pub fn apply_mount_in_place(doc: &mut IniDoc, enabled: bool) {
    if enabled {
        doc.set(SECTION_SYSTEM_SETTINGS, CVAR_MOUNT_IN_PLACE, "1");
    } else {
        doc.remove(SECTION_SYSTEM_SETTINGS, CVAR_MOUNT_IN_PLACE);
    }
}

/// Game.ini wie Trebuchet WriteLastConnection: letzte Verbindung für -continuesession.
pub fn apply_last_connection(doc: &mut IniDoc, conn: &ServerConnection) {
    doc.set("SavedServers", "LastConnected", &format!("{}:{}", conn.address.trim(), conn.port));
    doc.set("SavedServers", "LastPassword", &conn.password);
    doc.set("SavedCoopData", "StartedListenServerSession", "False");
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINE: &str = "[Core.System]\r\nPaths=../a\r\nPaths=../b\r\n; Kommentar dw.MountModsInPlace=0\r\n\r\n[SystemSettings]\r\nr.Foo=1\r\n\r\n[Audio]\r\nUnfocusedVolumeMultiplier=0,0\r\n";

    #[test]
    fn roundtrip_is_unchanged() {
        for text in [ENGINE, "", "a=1", "[x]\nk=v\n", "[x]\r\nk=v"] {
            assert_eq!(IniDoc::parse(text).to_text(), text);
        }
    }

    #[test]
    fn invalid_encoding_is_reported_without_touching_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Engine.ini");
        for bytes in [
            &b"[Audio]\nName=M\xFCller\n"[..], b"\xEF\xBB\xBF\xFC", b"\xFF\xFE\x41",
            b"\xFF\xFE\x00\xD8", b"\xFE\xFF\xDC\x00", b"[\0x\0]\0",
        ] {
            fs::write(&path, bytes).unwrap();
            let err = load(&path).unwrap_err();
            assert!(err.contains("Engine.ini") && err.contains("UTF-"), "{err}");
            assert!(save_if_changed(&path, &IniDoc::parse("neu")).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert!(!backup_path(&path).exists());
        }
    }

    #[test]
    fn unchanged_value_keeps_spacing_bom_and_mixed_line_endings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Engine.ini");
        let text = "; Grüße\r\n[SystemSettings]\n  DW.MountModsInPlace = 1 \r\n";
        let bytes = format!("\u{feff}{text}").into_bytes();
        fs::write(&path, &bytes).unwrap();
        let mut doc = load(&path).unwrap();
        apply_mount_in_place(&mut doc, true);
        assert_eq!(doc.to_bytes(), bytes);
        assert!(!save_if_changed(&path, &doc).unwrap());
        assert!(!backup_path(&path).exists());
        apply_mount_in_place(&mut doc, false);
        assert!(save_if_changed(&path, &doc).unwrap());
        assert_eq!(fs::read(&path).unwrap(), "\u{feff}; Grüße\r\n".as_bytes());
        assert!(!save_if_changed(&path, &doc).unwrap());

        let be: Vec<_> = format!("\u{feff}{text}").encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(IniDoc::from_bytes(&be).unwrap().to_bytes(), be);
    }

    #[test]
    fn set_and_remove_keep_the_rest() {
        let mut doc = IniDoc::parse(ENGINE);
        apply_mount_in_place(&mut doc, true);
        assert_eq!(
            doc.to_text(),
            ENGINE.replace("r.Foo=1\r\n", "r.Foo=1\r\ndw.MountModsInPlace=1\r\n")
        );
        apply_mount_in_place(&mut doc, true);
        assert_eq!(doc.get("systemsettings", "DW.MOUNTMODSINPLACE").as_deref(), Some("1"));
        apply_mount_in_place(&mut doc, false);
        assert_eq!(doc.to_text(), ENGINE);
    }

    #[test]
    fn creates_and_removes_own_section() {
        let mut doc = IniDoc::parse("[Audio]\nX=1\n");
        apply_mount_in_place(&mut doc, true);
        assert_eq!(doc.to_text(), "[Audio]\nX=1\n\n[SystemSettings]\ndw.MountModsInPlace=1\n");
        apply_mount_in_place(&mut doc, false);
        assert_eq!(doc.to_text(), "[Audio]\nX=1\n\n");

        let mut empty = IniDoc::parse("");
        apply_mount_in_place(&mut empty, false);
        assert_eq!(empty.to_text(), "");
        apply_mount_in_place(&mut empty, true);
        assert_eq!(empty.to_text(), "[SystemSettings]\ndw.MountModsInPlace=1\n");
    }

    #[test]
    fn duplicate_sections_and_keys() {
        let text = "[SavedServers]\nLastConnected=1.1.1.1:1\nA=1\nLastConnected=2.2.2.2:2\n[Other]\nB=2\n[SavedServers]\nC=3\n";
        let mut doc = IniDoc::parse(text);
        let conn = ServerConnection { name: "x".into(), address: " 9.9.9.9 ".into(), port: 7779, password: "pw".into() };
        apply_last_connection(&mut doc, &conn);
        assert_eq!(
            doc.to_text(),
            "[SavedServers]\nLastConnected=9.9.9.9:7779\nA=1\nLastConnected=9.9.9.9:7779\nLastPassword=pw\n[Other]\nB=2\n[SavedServers]\nC=3\n\n[SavedCoopData]\nStartedListenServerSession=False\n"
        );
    }

    #[test]
    fn files_backup_and_encodings() {
        let dir = tempfile::tempdir().unwrap();
        let path = user_ini(dir.path(), "Engine");
        assert!(path.ends_with(r"ConanSandbox\Saved\Config\Windows\Engine.ini"));

        // Fehlende Datei und nichts zu tun: keine Datei anlegen.
        let mut doc = load(&path).unwrap();
        apply_mount_in_place(&mut doc, false);
        assert!(!save_if_changed(&path, &doc).unwrap());
        assert!(!path.exists());

        // UTF-16 mit BOM bleibt UTF-16, Sicherung einmalig mit altem Inhalt.
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = vec![0xFF, 0xFE];
        for u in "[Audio]\r\nX=1\r\n".encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        fs::write(&path, &bytes).unwrap();
        let mut doc = load(&path).unwrap();
        apply_mount_in_place(&mut doc, true);
        assert!(save_if_changed(&path, &doc).unwrap());
        assert!(!save_if_changed(&path, &doc).unwrap());
        assert_eq!(fs::read(backup_path(&path)).unwrap(), bytes);
        let written = fs::read(&path).unwrap();
        assert_eq!(&written[..2], &[0xFF, 0xFE]);
        assert_eq!(load(&path).unwrap().get("SystemSettings", "dw.MountModsInPlace").as_deref(), Some("1"));

        apply_mount_in_place(&mut doc, false);
        save_if_changed(&path, &doc).unwrap();
        assert_eq!(fs::read(backup_path(&path)).unwrap(), bytes, "Sicherung wird nicht überschrieben");
    }
}
