//! Gemeinsame Schnittstelle der Download-Wege: eingebaut (steamroom, Standard) und steamcmd (Ausweichweg).
//!
//! Beide Wege laden nach <mods>\steamapps\workshop\content\440900\<id>\, damit schon geladene Mods bei einem
//! Wechsel weiter gelten.
use crate::core::mods;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// Ereignisse eines Download-Laufs für die Fortschrittsanzeige.
#[derive(Debug, Clone, PartialEq)]
pub enum DlEvent {
    /// Statuszeile ohne bestimmte Mod (Anmeldung, Vorbereitung).
    Status(String),
    /// Download einer Mod beginnt.
    Started(String),
    /// Fortschritt der laufenden Mod in Bytes.
    Bytes { id: String, done: u64, total: u64 },
    /// Mod fertig. manifest_id 0 = unbekannt; fetched = tatsächlich übers Netz geladene Bytes (0 = unbekannt oder
    /// nichts nötig).
    Finished { id: String, manifest_id: u64, fetched: u64 },
    /// Vorbereitung (Manifeste): so viele Mods von total sind bereit oder gescheitert.
    Prepared { done: usize, total: usize },
}

pub struct Request<'a> {
    /// Installationsordner (<data>\mods).
    pub mods_root: &'a Path,
    pub ids: &'a [String],
    /// Erwartete Größe je Mod (Workshop-Details), für den Fortschritt.
    pub sizes: &'a HashMap<String, u64>,
    pub cancel: &'a AtomicBool,
}

impl Request<'_> {
    pub fn size_of(&self, id: &str) -> u64 {
        self.sizes.get(id).copied().unwrap_or(0)
    }
}

#[derive(Debug, Default)]
pub struct BatchResult {
    /// Fertig geladene Mods mit Manifest-ID (0 = unbekannt).
    pub succeeded: Vec<(String, u64)>,
    /// Fehlgeschlagene Mods mit Grund.
    pub failed: Vec<(String, String)>,
    /// Gesetzt, wenn der ganze Lauf endete, bevor alle Mods versucht waren (Abbrechen oder schwerer Fehler).
    pub aborted: Option<String>,
}

pub trait ModDownloader {
    /// Kurzname fürs Protokoll.
    fn name(&self) -> &'static str;
    /// Lädt alle Mods der Anfrage. Kehrt immer zurück, auch nach Abbrechen (dann mit aborted).
    fn download(&self, req: &Request, on_event: &mut dyn FnMut(&DlEvent)) -> BatchResult;
}

/// Lädt über den gewählten Weg. Jede Mod ist während ihres Downloads als unvollständig markiert; die Markierung
/// verschwindet nur, wenn der Weg Erfolg meldet und die Mod-Datei danach auflösbar ist.
pub fn run(dl: &dyn ModDownloader, req: &Request, on_event: &mut dyn FnMut(&DlEvent)) -> BatchResult {
    let content = mods::content_dir(req.mods_root);
    for id in req.ids {
        if let Err(e) = mods::mark_incomplete(&content, id) {
            return BatchResult { aborted: Some(e), ..Default::default() };
        }
    }
    let mut result = dl.download(req, on_event);
    let (ok, no_file): (Vec<_>, Vec<_>) =
        result.succeeded.drain(..).partition(|(id, _)| mods::resolve_mod_file(&content.join(id)).is_some());
    result.succeeded = ok;
    for (id, _) in no_file {
        result.failed.push((id, "nach dem Download keine Mod-Datei (.pak) gefunden".into()));
    }
    for (id, _) in &result.succeeded {
        mods::clear_incomplete(&content, id);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    /// Testweg: lädt "ok" vollständig, "halb" schreibt eine Datei und scheitert, "leer" meldet Erfolg ohne Datei.
    struct Fake {
        seen_marked: RefCell<Vec<String>>,
        abort_after_first: bool,
    }

    impl ModDownloader for Fake {
        fn name(&self) -> &'static str {
            "test"
        }
        fn download(&self, req: &Request, on_event: &mut dyn FnMut(&DlEvent)) -> BatchResult {
            let content = mods::content_dir(req.mods_root);
            let mut r = BatchResult::default();
            for id in req.ids {
                if mods::is_incomplete(&content, id) {
                    self.seen_marked.borrow_mut().push(id.clone());
                }
                on_event(&DlEvent::Started(id.clone()));
                let dir = content.join(id);
                fs::create_dir_all(&dir).unwrap();
                match id.as_str() {
                    "1" => {
                        fs::write(dir.join("m.pak"), b"ok").unwrap();
                        r.succeeded.push((id.clone(), 42));
                        if self.abort_after_first {
                            r.aborted = Some("Abgebrochen.".into());
                            return r;
                        }
                    }
                    "2" => {
                        fs::write(dir.join("m.pak"), b"ha").unwrap();
                        r.failed.push((id.clone(), "kaputt".into()));
                    }
                    _ => r.succeeded.push((id.clone(), 0)),
                }
            }
            r
        }
    }

    #[test]
    fn markers_follow_the_outcome() {
        let tmp = tempfile::tempdir().unwrap();
        let content = mods::content_dir(tmp.path());
        let ids: Vec<String> = ["1", "2", "3"].iter().map(|s| s.to_string()).collect();
        let sizes = HashMap::new();
        let cancel = AtomicBool::new(false);
        let req = Request { mods_root: tmp.path(), ids: &ids, sizes: &sizes, cancel: &cancel };
        let fake = Fake { seen_marked: RefCell::new(Vec::new()), abort_after_first: false };
        let mut events = Vec::new();
        let r = run(&fake, &req, &mut |e| events.push(e.clone()));
        assert_eq!(*fake.seen_marked.borrow(), ids, "während des Downloads markiert");
        assert_eq!(r.succeeded, vec![("1".to_string(), 42)]);
        let failed: Vec<&str> = r.failed.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(failed, ["2", "3"]);
        assert!(r.failed[1].1.contains("keine Mod-Datei"));
        assert!(mods::usable_mod_file(&content, "1").is_some());
        assert!(mods::usable_mod_file(&content, "2").is_none(), "halbe Datei gilt nicht");
        assert!(mods::is_incomplete(&content, "2") && mods::is_incomplete(&content, "3"));
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn aborted_run_keeps_untouched_mods_marked() {
        let tmp = tempfile::tempdir().unwrap();
        let content = mods::content_dir(tmp.path());
        let ids: Vec<String> = ["1", "2"].iter().map(|s| s.to_string()).collect();
        let sizes = HashMap::new();
        let cancel = AtomicBool::new(false);
        let req = Request { mods_root: tmp.path(), ids: &ids, sizes: &sizes, cancel: &cancel };
        let fake = Fake { seen_marked: RefCell::new(Vec::new()), abort_after_first: true };
        let r = run(&fake, &req, &mut |_| {});
        assert_eq!(r.aborted.as_deref(), Some("Abgebrochen."));
        assert!(mods::usable_mod_file(&content, "1").is_some(), "vor dem Abbruch fertige Mod bleibt gültig");
        assert!(mods::is_incomplete(&content, "2"));
    }
}
