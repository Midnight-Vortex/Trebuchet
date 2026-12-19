//! Zustand zwischen zwei Starts (state.json): aktuelle Modliste, Stand je Mod, Herkunft der Liste.
use crate::core::config::ServerConnection;
use crate::core::fsutil;
use crate::core::teamspeak::PluginState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModState {
    pub title: String,
    /// time_updated aus dem Workshop beim letzten erfolgreichen Download.
    pub time_updated: i64,
    pub file_size: u64,
    /// Aufgelöste Mod-Datei (pak).
    pub file: String,
    /// Manifest-ID (hcontent_file) des geladenen Stands, 0 = unbekannt (z. B. ältere state.json).
    pub manifest_id: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Die gültige Liste in Ladereihenfolge.
    pub modlist: Vec<String>,
    /// Kennung der Quelle (source::fingerprint, nicht die Adresse) und Liste beim letzten erfolgreichen Abruf.
    /// Ein "source_url" aus älteren state.json wird ignoriert.
    pub source_key: String,
    pub source_list: Vec<String>,
    /// Zeitpunkt (Unix, UTC) des letzten erfolgreichen Abrufs von der Quelle.
    pub last_sync: i64,
    /// Die gültige Liste stammt aus einem Mod-Mismatch des Servers.
    pub from_mismatch: bool,
    pub mismatch_time: i64,
    pub mismatch_server: String,
    /// Liste der Quelle zum Zeitpunkt der Übernahme des Mismatch.
    pub source_list_at_mismatch: Vec<String>,
    /// Bis zu diesem Zeitpunkt sind Mismatches erledigt (übernommen oder abgelehnt).
    pub handled_mismatch_time: i64,
    /// Verbindung aus der Quelle (JSON), falls dort eine stand.
    pub source_connection: Option<ServerConnection>,
    /// Folgt die Serverwahl der Quelle? None bei alten Ständen ohne Herkunft.
    pub server_from_source: Option<bool>,
    pub mods: BTreeMap<String, ModState>,
    /// Stand des TeamSpeak-Plugins.
    pub teamspeak: PluginState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncOutcome {
    Updated,
    Unchanged,
    KeptMismatch,
}

impl State {
    pub fn load(path: &Path) -> State {
        fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fsutil::write_atomic(path, text.as_bytes())
    }

    /// Neue Liste von der Quelle übernehmen. Eine Liste aus einem Mismatch bleibt, bis die Quelle sich seit der
    /// Übernahme geändert hat oder dieselbe Liste liefert.
    pub fn apply_source_list(&mut self, source_key: &str, list: Vec<String>, now: i64) -> SyncOutcome {
        if self.source_key != source_key {
            self.from_mismatch = false;
        }
        self.source_key = source_key.to_string();
        self.source_list = list.clone();
        self.last_sync = now;
        if self.from_mismatch {
            if list == self.modlist || list != self.source_list_at_mismatch {
                self.from_mismatch = false;
                self.modlist = list;
                return SyncOutcome::Updated;
            }
            return SyncOutcome::KeptMismatch;
        }
        if self.modlist == list {
            SyncOutcome::Unchanged
        } else {
            self.modlist = list;
            SyncOutcome::Updated
        }
    }

    /// Liste aus einem Mismatch übernehmen.
    pub fn apply_mismatch(&mut self, list: Vec<String>, time: i64, server: &str) {
        self.source_list_at_mismatch = self.source_list.clone();
        self.modlist = list;
        self.from_mismatch = true;
        self.mismatch_time = time;
        self.mismatch_server = server.to_string();
        self.handled_mismatch_time = self.handled_mismatch_time.max(time);
    }

    /// Ein Mismatch ist offen, wenn er neuer als der letzte Abruf und als die letzte Entscheidung ist und seine Liste
    /// von der aktuellen abweicht.
    pub fn is_mismatch_pending(&self, time: i64, list: &[String]) -> bool {
        // Vor dem ersten Abruf gibt es keine eigene Liste, mit der ein alter Mismatch verglichen werden könnte.
        self.last_sync > 0 && !list.is_empty() && time > self.last_sync && time > self.handled_mismatch_time && list != self.modlist.as_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn source_sync_and_mismatch_rules() {
        let mut s = State::default();
        assert!(!s.is_mismatch_pending(300, &l(&["1"])), "vor dem ersten Abruf nichts anbieten");
        assert_eq!(s.apply_source_list("u", l(&["1", "2"]), 100), SyncOutcome::Updated);
        assert_eq!(s.apply_source_list("u", l(&["1", "2"]), 200), SyncOutcome::Unchanged);

        // Mismatch nach dem Abruf mit anderer Liste ist offen, ältere oder gleiche nicht.
        assert!(s.is_mismatch_pending(300, &l(&["1", "2", "3"])));
        assert!(!s.is_mismatch_pending(150, &l(&["1", "2", "3"])));
        assert!(!s.is_mismatch_pending(300, &l(&["1", "2"])));

        s.apply_mismatch(l(&["1", "2", "3"]), 300, "1.2.3.4:7777");
        assert!(s.from_mismatch);
        assert!(!s.is_mismatch_pending(300, &l(&["9"])));

        // Quelle unverändert: Mismatch-Liste bleibt.
        assert_eq!(s.apply_source_list("u", l(&["1", "2"]), 400), SyncOutcome::KeptMismatch);
        assert_eq!(s.modlist, l(&["1", "2", "3"]));
        // Quelle geändert: Liste der Quelle gilt wieder.
        assert_eq!(s.apply_source_list("u", l(&["1", "2", "4"]), 500), SyncOutcome::Updated);
        assert!(!s.from_mismatch);
        assert_eq!(s.modlist, l(&["1", "2", "4"]));

        // Quelle liefert dieselbe Liste wie der Mismatch: Kennzeichen weg.
        s.apply_mismatch(l(&["7"]), 600, "");
        assert_eq!(s.apply_source_list("u", l(&["7"]), 700), SyncOutcome::Updated);
        assert!(!s.from_mismatch);

        // Andere Quelle: Kennzeichen weg.
        s.apply_mismatch(l(&["8"]), 800, "");
        assert_eq!(s.apply_source_list("anders", l(&["7"]), 900), SyncOutcome::Updated);
        assert!(!s.from_mismatch);
    }

    #[test]
    fn save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        assert_eq!(State::load(&path), State::default());
        let mut s = State { modlist: l(&["5"]), ..Default::default() };
        s.mods.insert("5".into(), ModState { title: "T".into(), time_updated: 3, file_size: 4, file: "f".into(), manifest_id: 77 });
        s.save(&path).unwrap();
        assert_eq!(State::load(&path), s);

        // Ältere state.json ohne manifest_id bleibt lesbar.
        fs::write(&path, r#"{"modlist":["5"],"mods":{"5":{"title":"T","time_updated":3,"file_size":4,"file":"f"}}}"#).unwrap();
        let old = State::load(&path);
        assert_eq!(old.mods["5"].time_updated, 3);
        assert_eq!(old.mods["5"].manifest_id, 0);

        // Ältere state.json mit Adresse der Quelle: wird gelesen, die Adresse aber nicht wieder gespeichert.
        fs::write(&path, r#"{"modlist":["5"],"source_url":"https://example.org/liste.json","last_sync":9}"#).unwrap();
        let older = State::load(&path);
        assert_eq!((older.modlist.len(), older.last_sync, older.source_key.as_str()), (1, 9, ""));
        older.save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("example.org"));
    }
}
