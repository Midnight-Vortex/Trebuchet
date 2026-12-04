//! Ablauf "Spielen" bzw. "Nur aktualisieren": B (Modliste) -> C (Mods) -> D (Start).
use crate::core::config::{Defaults, DownloadBackend, Settings};
use crate::core::download::{self, DlEvent, ModDownloader};
use crate::core::datadir::DataDir;
use crate::core::state::{ModState, State, SyncOutcome};
use crate::core::steam_paths::{BATTLEYE_EXE, SHIPPING_EXE};
use crate::core::workshop::ModDetails;
use crate::core::teamspeak::{self, Client, Install, PluginJob, PluginReport, PluginStatus};
use crate::core::modlist_source::ServerInfo;
use crate::core::{fsutil, ini, launch, log, modlist_source, mods, procs, selfupdate, source, steam_paths, steamcmd, steamroom, workshop};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub text: String,
    pub current: usize,
    pub total: usize,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Kein bekannter Fortschritt (Balken läuft durch).
    pub busy: bool,
}

pub trait Reporter {
    fn progress(&self, p: &Progress);
    /// Ja/Nein-Frage an den Spieler (blockiert, bis er antwortet). Ohne Oberfläche, z. B. in Tests: Nein.
    fn ask(&self, _question: &str) -> bool {
        false
    }
}

pub struct Job<'a> {
    pub data: &'a DataDir,
    pub settings: &'a mut Settings,
    pub state: &'a mut State,
    pub cancel: &'a AtomicBool,
    pub reporter: &'a dyn Reporter,
    /// Quelle der Modliste (in der App source::url(), fest eingebaut); leer = keine.
    pub source: &'a str,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    pub message: String,
    pub warnings: Vec<String>,
    pub launched: bool,
    pub settings_changed: bool,
    /// Slingshot soll sich danach beenden (das Setup des Updates läuft).
    pub quit: bool,
    /// Ergebnis des Abrufs der Quelle für die Statusanzeige (Zusatzfelder der Mod-API); None = nicht abgerufen.
    #[serde(skip)]
    pub source: Option<Result<Option<ServerInfo>, String>>,
}

pub fn is_game_running() -> bool {
    procs::is_running(SHIPPING_EXE)
}

fn step(job: &Job, text: &str) -> Result<(), String> {
    if job.cancel.load(Ordering::SeqCst) {
        return Err("Abgebrochen.".into());
    }
    log::info(text);
    job.reporter.progress(&Progress { text: text.to_string(), busy: true, ..Default::default() });
    Ok(())
}

fn short_list(items: &[String]) -> String {
    let mut s = items.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 5 {
        s.push_str(&format!(" und {} weitere", items.len() - 5));
    }
    s
}

/// Was der Ablauf am Ende tut.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Nur Modliste, Mods und TeamSpeak-Plugin aktualisieren.
    Update,
    /// Knopf "Starten": Spiel und TeamSpeak starten, aber mit keinem Server verbinden.
    Launch,
    /// Knopf "Beitreten": Spiel und TeamSpeak starten und mit den Servern verbinden.
    Join,
}

pub fn run(mut job: Job, mode: Mode) -> Result<Outcome, String> {
    let play = mode != Mode::Update;
    let join = mode == Mode::Join;
    let mut out = Outcome::default();
    if is_game_running() || procs::is_running(BATTLEYE_EXE) {
        return Err("Conan Exiles läuft bereits. Mods werden erst nach dem Beenden des Spiels aktualisiert.".into());
    }
    let game_dir = if play { Some(steam_paths::effective_game_dir(&job.settings.game_dir)?) } else { None };
    if play && !procs::is_running("steam.exe") {
        return Err("Steam läuft nicht. Bitte Steam starten und danach erneut versuchen.".into());
    }

    sync_modlist(&mut job, &mut out)?;
    let files = update_mods(&mut job, &mut out)?;
    teamspeak_step(&mut job, &mut out, play, join)?;

    let Some(game_dir) = game_dir else {
        out.message = format!("{} Mods aktuell.", files.len());
        return Ok(out);
    };
    step(&job, "Spiel wird vorbereitet …")?;
    prepare_ini(&game_dir, job.settings)?;
    let modlist_file = job.data.modlist_file();
    launch::write_modlist(&modlist_file, &files)?;
    let auto_connect = join && job.settings.server.is_set();
    step(&job, "Conan Exiles wird gestartet …")?;
    let pid = launch::start_game(&game_dir, job.settings.battleye, &modlist_file, auto_connect)?;
    log::info(&format!(
        "Spiel gestartet (PID {pid}, {} Mods, BattlEye {}, Direktverbindung {})",
        files.len(),
        job.settings.battleye,
        auto_connect
    ));
    out.launched = true;
    out.message = if auto_connect {
        format!("Spiel gestartet, Verbindung zu {} …", display_server(job.settings))
    } else {
        "Spiel gestartet.".to_string()
    };
    Ok(out)
}

/// TeamSpeak: Plugin prüfen und aktualisieren, beim Spielen TeamSpeak starten und (nur bei "Beitreten") verbinden. Probleme werden zu
/// Warnungen; das Spiel startet trotzdem.
fn teamspeak_step(job: &mut Job, out: &mut Outcome, play: bool, join: bool) -> Result<(), String> {
    if !job.settings.ts_enabled {
        return Ok(());
    }
    let install = match teamspeak::detect(&job.settings.ts_dir) {
        Ok(i) => i,
        Err(e) => {
            log::info(&format!("TeamSpeak: {e}"));
            return Ok(());
        }
    };
    let d = Defaults::embedded();
    let client = teamspeak::System { exe: install.exe() };
    let connect =
        if join && job.settings.ts_autoconnect { teamspeak::connect_url(&d.ts3_server, &job.settings.character_name) } else { None };
    let mut restarted = false;
    if !d.ts3_plugin_url.trim().is_empty() {
        step(job, "TeamSpeak-Plugin wird geprüft …")?;
        restarted = sync_ts_plugin(job, out, &install, &client, connect.as_deref(), &d.ts3_plugin_url)?.restarted;
    }
    if play && job.settings.ts_autostart && !restarted {
        if client.is_running() {
            log::info("TeamSpeak läuft bereits, keine neue Verbindung");
        } else {
            step(job, "TeamSpeak wird gestartet …")?;
            match client.start(connect.as_deref()) {
                Ok(()) => log::info(&format!(
                    "TeamSpeak gestartet ({}){}",
                    install.exe().display(),
                    connect.as_deref().map(|c| format!(", Verbindung {c}")).unwrap_or_default()
                )),
                Err(e) => {
                    log::error(&format!("TeamSpeak-Start: {e}"));
                    out.warnings.push(format!("TeamSpeak 3 konnte nicht gestartet werden ({e}); das Spiel startet trotzdem."));
                }
            }
        }
    }
    Ok(())
}

fn sync_ts_plugin(
    job: &mut Job,
    out: &mut Outcome,
    install: &Install,
    client: &dyn Client,
    connect: Option<&str>,
    url: &str,
) -> Result<PluginReport, String> {
    let reporter = job.reporter;
    let ask = |q: &str| {
        log::info(&format!("Frage: {q}"));
        let yes = reporter.ask(q);
        log::info(if yes { "Antwort: Ja" } else { "Antwort: Nein" });
        yes
    };
    let plugins_dir = install.plugins_dir();
    let rep = teamspeak::sync_plugin(&PluginJob { url, plugins_dir: &plugins_dir, client, connect, ask: &ask }, &mut job.state.teamspeak);
    job.state.save(&job.data.state_file())?;
    out.warnings.extend(rep.warnings.iter().cloned());
    if rep.first_install {
        out.warnings.push(teamspeak::FIRST_INSTALL_HINT.into());
    }
    Ok(rep)
}

/// Knopf "Plugin jetzt prüfen/installieren".
pub fn run_teamspeak_plugin(mut job: Job) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    let install = teamspeak::detect(&job.settings.ts_dir)?;
    let d = Defaults::embedded();
    if d.ts3_plugin_url.trim().is_empty() {
        return Err("Für das TeamSpeak-Plugin ist keine Adresse hinterlegt.".into());
    }
    let client = teamspeak::System { exe: install.exe() };
    let connect = if job.settings.ts_autoconnect { teamspeak::connect_url(&d.ts3_server, &job.settings.character_name) } else { None };
    step(&job, "TeamSpeak-Plugin wird geprüft …")?;
    let rep = sync_ts_plugin(&mut job, &mut out, &install, &client, connect.as_deref(), &d.ts3_plugin_url)?;
    let v = job.state.teamspeak.version.clone();
    out.message = match rep.status {
        PluginStatus::Current => format!("TeamSpeak-Plugin {v} ist aktuell."),
        PluginStatus::Installed => format!("TeamSpeak-Plugin {v} installiert."),
        PluginStatus::Outdated => format!("TeamSpeak-Plugin {v} ist veraltet."),
        PluginStatus::Unchecked => format!("TeamSpeak-Plugin {v} installiert, Server nicht erreichbar."),
        PluginStatus::Missing => {
            return Err(out.warnings.first().cloned().unwrap_or_else(|| "TeamSpeak-Plugin nicht installiert.".into()))
        }
    };
    Ok(out)
}

/// Knopf "TeamSpeak 3 installieren": offiziellen Installer laden, Größe und SHA-256 prüfen, sichtbar starten.
pub fn run_teamspeak_installer(job: Job) -> Result<Outcome, String> {
    let d = Defaults::embedded();
    let spec = teamspeak::InstallerSpec { url: d.ts3_installer_url, size: d.ts3_installer_size, sha256: d.ts3_installer_sha256 };
    const TEXT: &str = "TeamSpeak 3 wird heruntergeladen …";
    step(&job, TEXT)?;
    let mut last: Option<Instant> = None;
    let path = teamspeak::download_installer(&spec, &job.data.downloads_dir(), job.cancel, &mut |done| {
        let now = Instant::now();
        if done < spec.size && last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(200)) {
            return;
        }
        last = Some(now);
        job.reporter.progress(&Progress { text: TEXT.into(), bytes_done: done, bytes_total: spec.size, ..Default::default() });
    })?;
    step(&job, "TeamSpeak-Installer wird gestartet …")?;
    teamspeak::run_installer(&path)?;
    log::info(&format!("TeamSpeak-Installer gestartet: {}", path.display()));
    Ok(Outcome {
        message: "Der TeamSpeak-3-Installer wurde gestartet. Nach der Installation hier erneut prüfen.".into(),
        ..Default::default()
    })
}

/// Knopf "Slingshot aktualisieren": neuestes Setup laden und starten; Slingshot beendet sich danach.
pub fn run_self_update(job: Job, confirmed: Option<&str>) -> Result<Outcome, String> {
    let d = Defaults::embedded();
    step(&job, "Update wird gesucht …")?;
    let Some(update) = selfupdate::check(&d.launcher_update_url, env!("CARGO_PKG_VERSION"))? else {
        return Ok(Outcome { message: "Slingshot ist aktuell.".into(), ..Default::default() });
    };
    // Der Spieler hat genau eine Fassung bestätigt; liegt inzwischen eine andere vor, wird neu gefragt.
    if confirmed != Some(update.version.as_str()) {
        return Err(format!("Inzwischen liegt Slingshot {} vor. Bitte das Update erneut bestätigen.", update.version));
    }
    let text = format!("Slingshot {} wird heruntergeladen …", update.version);
    step(&job, &text)?;
    let mut last: Option<Instant> = None;
    let path = selfupdate::download(&update, &job.data.downloads_dir(), job.cancel, &mut |done, total| {
        let now = Instant::now();
        if (total == 0 || done < total) && last.is_some_and(|t| now.duration_since(t) < Duration::from_millis(200)) {
            return;
        }
        last = Some(now);
        job.reporter.progress(&Progress { text: text.clone(), bytes_done: done, bytes_total: total, busy: total == 0, ..Default::default() });
    })?;
    step(&job, "Setup wird gestartet …")?;
    selfupdate::run_setup(&path)?;
    log::info(&format!("Update {} gestartet: {}", update.version, path.display()));
    Ok(Outcome { message: format!("Slingshot {} wird installiert und startet danach neu.", update.version), quit: true, ..Default::default() })
}

/// Engine.ini (Mods direkt einbinden) und, mit Serververbindung, Game.ini (letzte Verbindung) schonend setzen.
fn prepare_ini(game_dir: &Path, settings: &Settings) -> Result<(), String> {
    let engine = ini::user_ini(game_dir, "Engine");
    let mut doc = ini::load(&engine)?;
    ini::apply_mount_in_place(&mut doc, settings.mount_mods_in_place);
    ini::save_if_changed(&engine, &doc)?;
    if settings.server.is_set() {
        if settings.server.port == 0 {
            return Err("Der Port des Servers ist ungültig (Einstellungen).".into());
        }
        let game = ini::user_ini(game_dir, "Game");
        let mut doc = ini::load(&game)?;
        ini::apply_last_connection(&mut doc, &settings.server);
        ini::save_if_changed(&game, &doc)?;
    }
    Ok(())
}

fn display_server(s: &Settings) -> String {
    if s.server.name.trim().is_empty() {
        format!("{}:{}", s.server.address.trim(), s.server.port)
    } else {
        s.server.name.trim().to_string()
    }
}

/// B: Modliste von der Quelle holen; ohne Quelle oder Netz mit der letzten Liste weitermachen.
fn sync_modlist(job: &mut Job, out: &mut Outcome) -> Result<(), String> {
    step(job, "Modliste wird abgerufen …")?;
    let url = job.source.trim().to_string();
    // Meldungen von fetch nennen die Adresse nicht.
    let fetched = modlist_source::fetch(&url);
    if !url.is_empty() {
        out.source = Some(fetched.as_ref().map(|l| l.server.clone()).map_err(Clone::clone));
    }
    match fetched {
        Ok(list) => {
            if list.mods.is_empty() {
                return Err("Die Quelle liefert eine leere Modliste.".into());
            }
            if !list.skipped.is_empty() {
                out.warnings.push(format!(
                    "{} Einträge ohne Workshop-ID übersprungen: {}",
                    list.skipped.len(),
                    short_list(&list.skipped)
                ));
            }
            if job.state.apply_source_list(&source::fingerprint(&url), list.mods, fsutil::now_unix()) == SyncOutcome::KeptMismatch {
                out.warnings.push("Die vom Server gemeldete Liste (Mod-Mismatch) gilt weiter, die Quelle hat sich nicht geändert.".into());
            }
            if let Some(conn) = list.connection {
                // Ein vom Spieler selbst eingetragener Server hat Vorrang: Die Verbindung der Quelle wird nur
                // übernommen, solange in den Einstellungen noch die Vorgabe oder die letzte Verbindung der Quelle steht.
                let untouched = !job.settings.server.is_set()
                    || job.settings.server == Settings::default().server
                    || job.state.source_connection.as_ref() == Some(&job.settings.server);
                job.state.source_connection = Some(conn.clone());
                if untouched && job.settings.server != conn {
                    job.settings.server = conn;
                    out.settings_changed = true;
                }
            }
            job.state.save(&job.data.state_file())?;
        }
        Err(e) => {
            if job.state.modlist.is_empty() {
                return Err(format!("Modliste nicht verfügbar: {e}."));
            }
            log::error(&format!("Quelle: {e}"));
            out.warnings.push(format!("{e}; die zuletzt geholte Liste wird benutzt."));
        }
    }
    Ok(())
}

/// C: Details holen, fehlende oder veraltete Mods laden, alle Mod-Dateien auflösen.
fn update_mods(job: &mut Job, out: &mut Outcome) -> Result<Vec<PathBuf>, String> {
    step(job, "Mod-Informationen werden abgerufen …")?;
    let modlist = job.state.modlist.clone();
    let details = match workshop::fetch_details(&modlist) {
        Ok(d) => d,
        Err(e) => {
            log::error(&format!("Workshop: {e}"));
            out.warnings.push(format!("Steam-Workshop nicht erreichbar ({e}); vorhandene Mods werden benutzt."));
            HashMap::new()
        }
    };
    let content = mods::content_dir(&job.data.mods_dir());
    let mut unavailable = Vec::new();
    let mut todo = Vec::new();
    for id in &modlist {
        let d = details.get(id);
        if let Some(d) = d {
            if let Some(s) = job.state.mods.get_mut(id) {
                if !d.title.is_empty() {
                    s.title = d.title.clone();
                }
            }
            if d.is_legacy() {
                out.warnings.push(format!("\"{}\" ist als Legacy-Mod gekennzeichnet.", d.title));
            }
        }
        if !mods::needs_update(id, d, job.state, &content) {
            continue;
        }
        match d {
            Some(d) if !d.available => {
                if mods::usable_mod_file(&content, id).is_some() {
                    out.warnings.push(format!("Mod {id} ist im Workshop nicht mehr verfügbar; die vorhandene Fassung wird benutzt."));
                } else {
                    unavailable.push(id.clone());
                }
            }
            _ => todo.push(id.clone()),
        }
    }
    if !unavailable.is_empty() {
        return Err(format!("Diese Mods sind im Steam-Workshop nicht verfügbar: {}", short_list(&unavailable)));
    }
    let mut download_error = None;
    if !todo.is_empty() {
        let titles = known_titles(job.state);
        let result = download(job, &todo, &details, &titles);
        // Erfolgreiche Downloads auch bei Abbruch oder Fehler merken.
        match result {
            Ok(d) => {
                for (id, entry) in d.succeeded {
                    job.state.mods.insert(id, entry);
                }
                if let Some(e) = d.aborted {
                    download_error = Some(e);
                } else if !d.failed.is_empty() {
                    let titles = known_titles(job.state);
                    let names: Vec<String> = d.failed.iter().map(|id| title_of(id, &details, &titles)).collect();
                    download_error = Some(failure_message(&names, job.settings.download_backend));
                }
            }
            Err(e) => download_error = Some(e),
        }
    }

    job.state.save(&job.data.state_file())?;
    if let Some(e) = download_error {
        return Err(e);
    }
    let titles = known_titles(job.state);
    let mut files = Vec::new();
    let mut missing = Vec::new();
    for id in &modlist {
        match mods::usable_mod_file(&content, id) {
            Some(f) => files.push(f),
            None => missing.push(title_of(id, &details, &titles)),
        }
    }
    if !missing.is_empty() {
        return Err(format!("{} Mods fehlen: {}", missing.len(), short_list(&missing)));
    }
    Ok(files)
}

/// Meldung für Mods, die auch nach dem zweiten Versuch fehlen; beim eingebauten Weg mit Hinweis auf steamcmd.
fn failure_message(names: &[String], backend: DownloadBackend) -> String {
    let mut msg = format!("Download fehlgeschlagen für: {}. Bitte später erneut versuchen.", short_list(names));
    if backend == DownloadBackend::Steamroom {
        msg.push_str(" Klappt es weiter nicht, in den Einstellungen \"Download über: steamcmd (Ausweichweg)\" wählen.");
    }
    msg
}

fn title_of(id: &str, details: &HashMap<String, ModDetails>, titles: &HashMap<String, String>) -> String {
    details
        .get(id)
        .map(|d| d.title.clone())
        .filter(|t| !t.is_empty())
        .or_else(|| titles.get(id).cloned().filter(|t| !t.is_empty()))
        .unwrap_or_else(|| id.to_string())
}

fn known_titles(state: &State) -> HashMap<String, String> {
    state.mods.iter().map(|(id, m)| (id.clone(), m.title.clone())).collect()
}

struct Downloaded {
    succeeded: Vec<(String, ModState)>,
    failed: Vec<String>,
    aborted: Option<String>,
}

/// Wandelt die Ereignisse der Download-Wege in die Fortschrittsanzeige um (Bytes höchstens 5-mal pro Sekunde).
struct ProgressMapper<'a> {
    total: usize,
    bytes_total: u64,
    sizes: &'a HashMap<String, u64>,
    finished: HashSet<String>,
    bytes_finished: u64,
    current: String,
    partial: u64,
    status: String,
    last_emit: Option<Instant>,
}

impl<'a> ProgressMapper<'a> {
    fn new(sizes: &'a HashMap<String, u64>, total: usize) -> Self {
        ProgressMapper {
            total,
            bytes_total: sizes.values().sum(),
            sizes,
            finished: HashSet::new(),
            bytes_finished: 0,
            current: String::new(),
            partial: 0,
            status: String::new(),
            last_emit: None,
        }
    }

    /// Neuer Stand, falls er gemeldet werden soll.
    fn apply(&mut self, ev: &DlEvent, title: impl Fn(&str) -> String, now: Instant) -> Option<Progress> {
        let force = match ev {
            DlEvent::Status(t) => {
                self.status = t.clone();
                true
            }
            DlEvent::Started(id) => {
                self.current = id.clone();
                self.partial = 0;
                true
            }
            DlEvent::Bytes { id, done, .. } => {
                if *id == self.current {
                    self.partial = (*done).min(self.sizes.get(id).copied().unwrap_or(u64::MAX));
                }
                false
            }
            DlEvent::Finished { id, .. } => {
                if self.finished.insert(id.clone()) {
                    self.bytes_finished += self.sizes.get(id).copied().unwrap_or(0);
                }
                if *id == self.current {
                    self.current.clear();
                    self.partial = 0;
                }
                true
            }
        };
        if !force && self.last_emit.is_some_and(|t| now.duration_since(t) < Duration::from_millis(200)) {
            return None;
        }
        self.last_emit = Some(now);
        let done = self.finished.len();
        let text = if !self.current.is_empty() {
            format!("Mod {} von {}: {}", (done + 1).min(self.total), self.total, title(&self.current))
        } else if !self.status.is_empty() && done == 0 {
            self.status.clone()
        } else {
            format!("{} Mods werden aktualisiert …", self.total)
        };
        Some(Progress {
            text,
            current: done,
            total: self.total,
            bytes_done: (self.bytes_finished + self.partial).min(self.bytes_total),
            bytes_total: self.bytes_total,
            busy: self.bytes_total == 0,
        })
    }
}

fn download(
    job: &Job,
    todo: &[String],
    details: &HashMap<String, ModDetails>,
    titles: &HashMap<String, String>,
) -> Result<Downloaded, String> {
    let downloader: Box<dyn ModDownloader> = match job.settings.download_backend {
        DownloadBackend::Steamcmd => {
            step(job, "steamcmd wird vorbereitet …")?;
            Box::new(steamcmd::Steamcmd { exe: steamcmd::ensure_steamcmd(&job.data.steamcmd_dir())? })
        }
        DownloadBackend::Steamroom => {
            step(job, "Anmeldung bei Steam …")?;
            Box::new(steamroom::Steamroom::default())
        }
    };
    log::info(&format!("Download über {}: {} Mods", downloader.name(), todo.len()));
    let mods_root = job.data.mods_dir();
    let sizes: HashMap<String, u64> =
        todo.iter().map(|id| (id.clone(), details.get(id).map(|d| d.file_size).unwrap_or(0))).collect();
    let mut mapper = ProgressMapper::new(&sizes, todo.len());
    let mut on_event = |ev: &DlEvent| {
        if let Some(p) = mapper.apply(ev, |id| title_of(id, details, titles), Instant::now()) {
            job.reporter.progress(&p);
        }
    };
    on_event(&DlEvent::Status(format!("{} Mods werden aktualisiert …", todo.len())));
    let req = download::Request { mods_root: &mods_root, ids: todo, sizes: &sizes, cancel: job.cancel };
    let result = download::run(downloader.as_ref(), &req, &mut on_event);

    for (id, why) in &result.failed {
        log::error(&format!("Mod {id} nicht geladen: {why}"));
    }
    let content = mods::content_dir(&mods_root);
    let succeeded = result
        .succeeded
        .into_iter()
        .map(|(id, manifest_id)| {
            let d = details.get(&id);
            let file = mods::resolve_mod_file(&content.join(&id)).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let entry = ModState {
                title: title_of(&id, details, titles),
                time_updated: d.map(|d| d.time_updated).unwrap_or(0),
                file_size: d.map(|d| d.file_size).unwrap_or(0),
                file,
                manifest_id: if manifest_id != 0 { manifest_id } else { d.map(|d| d.manifest_id).unwrap_or(0) },
            };
            (id, entry)
        })
        .collect();
    Ok(Downloaded { succeeded, failed: result.failed.into_iter().map(|(id, _)| id).collect(), aborted: result.aborted })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    struct Collect(Mutex<Vec<String>>);

    impl Reporter for Collect {
        fn progress(&self, p: &Progress) {
            self.0.lock().unwrap().push(p.text.clone());
        }
    }

    fn data_dir(root: &Path) -> DataDir {
        DataDir { path: root.to_path_buf(), base: root.to_path_buf(), fallback: false, custom: false }
    }

    #[test]
    fn without_source_and_list_there_is_a_clear_error() {
        let tmp = tempfile::tempdir().unwrap();
        let data = data_dir(tmp.path());
        let mut settings = Settings { ts_enabled: false, ..Default::default() };
        let mut state = State::default();
        let cancel = AtomicBool::new(false);
        let rep = Collect(Mutex::new(Vec::new()));
        let job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        let err = run(job, Mode::Update).unwrap_err();
        assert!(err.contains("Modliste nicht verfügbar"), "{err}");
    }

    #[test]
    fn update_with_present_mods_needs_no_download() {
        let tmp = tempfile::tempdir().unwrap();
        let data = data_dir(tmp.path());
        let content = mods::content_dir(&data.mods_dir());
        let mut state = State::default();
        // IDs, die es im Workshop nicht gibt: ohne Netz oder mit "nicht verfügbar" wird die vorhandene Datei benutzt.
        for id in ["9000000000000000001", "9000000000000000002"] {
            fs::create_dir_all(content.join(id)).unwrap();
            fs::write(content.join(id).join("m.pak"), b"x").unwrap();
            state.mods.insert(id.into(), ModState { title: format!("Mod {id}"), time_updated: 5, ..Default::default() });
            state.modlist.push(id.into());
        }
        let mut settings = Settings { ts_enabled: false, ..Default::default() };
        let cancel = AtomicBool::new(false);
        let rep = Collect(Mutex::new(Vec::new()));
        let job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        let out = run(job, Mode::Update).unwrap();
        assert_eq!(out.message, "2 Mods aktuell.");
        assert!(!out.launched);
        assert!(out.warnings.iter().any(|w| w.contains("zuletzt geholte Liste")));
        assert!(data.state_file().is_file());
        assert!(!data.steamcmd_dir().exists(), "steamcmd wurde nicht gebraucht");
        assert!(rep.0.lock().unwrap().iter().any(|t| t.contains("Modliste")));
    }

    #[test]
    fn progress_is_throttled_and_counts_finished_mods() {
        let sizes: HashMap<String, u64> = [("1".to_string(), 100), ("2".to_string(), 300)].into_iter().collect();
        let mut m = ProgressMapper::new(&sizes, 2);
        let t0 = Instant::now();
        let title = |id: &str| format!("Titel {id}");
        let p = m.apply(&DlEvent::Status("Anmeldung bei Steam …".into()), title, t0).unwrap();
        assert_eq!(p.text, "Anmeldung bei Steam …");
        assert_eq!(p.bytes_total, 400);
        let p = m.apply(&DlEvent::Started("1".into()), title, t0).unwrap();
        assert_eq!(p.text, "Mod 1 von 2: Titel 1");
        let bytes = |done| DlEvent::Bytes { id: "1".into(), done, total: 100 };
        assert!(m.apply(&bytes(10), title, t0 + Duration::from_millis(50)).is_none(), "zu früh");
        let p = m.apply(&bytes(500), title, t0 + Duration::from_millis(250)).unwrap();
        assert_eq!(p.bytes_done, 100, "nicht über die Größe der Mod hinaus");
        let fin = DlEvent::Finished { id: "1".into(), manifest_id: 9, fetched: 0 };
        let p = m.apply(&fin, title, t0 + Duration::from_millis(260)).unwrap();
        assert_eq!((p.current, p.bytes_done), (1, 100));
        m.apply(&fin, title, t0 + Duration::from_millis(270)).unwrap();
        let p = m.apply(&DlEvent::Started("2".into()), title, t0 + Duration::from_millis(280)).unwrap();
        assert_eq!((p.text.as_str(), p.current, p.bytes_done), ("Mod 2 von 2: Titel 2", 1, 100), "doppeltes Ende zählt einmal");
    }

    #[test]
    fn failure_message_points_to_the_fallback() {
        let names = vec!["A".to_string()];
        assert!(failure_message(&names, DownloadBackend::Steamroom).contains("steamcmd (Ausweichweg)"));
        assert!(!failure_message(&names, DownloadBackend::Steamcmd).contains("Ausweichweg"));
    }

    #[test]
    fn teamspeak_step_is_quiet_when_off_or_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let data = data_dir(tmp.path());
        let mut state = State::default();
        let cancel = AtomicBool::new(false);
        let rep = Collect(Mutex::new(Vec::new()));
        assert!(!rep.ask("Frage?"), "ohne Oberfläche immer Nein");
        // Aus: nichts passiert.
        let mut settings = Settings { ts_enabled: false, ..Default::default() };
        let mut job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        let mut out = Outcome::default();
        teamspeak_step(&mut job, &mut out, true, true).unwrap();
        assert!(out.warnings.is_empty());
        // An, aber ein Ordner ohne TeamSpeak: keine Warnung, kein Fehler (der Hinweis kommt in der Hauptansicht).
        let mut settings = Settings { ts_dir: tmp.path().to_string_lossy().into(), ..Default::default() };
        let mut job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        teamspeak_step(&mut job, &mut out, true, true).unwrap();
        assert!(out.warnings.is_empty());
        assert!(rep.0.lock().unwrap().is_empty());
        // Knopf "Plugin jetzt": klare Meldung ohne TeamSpeak.
        let mut settings = Settings { ts_dir: tmp.path().to_string_lossy().into(), ..Default::default() };
        let job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        assert!(run_teamspeak_plugin(job).unwrap_err().contains("nicht gefunden"));
    }

    #[test]
    fn cancel_stops_before_work() {
        let tmp = tempfile::tempdir().unwrap();
        let data = data_dir(tmp.path());
        let mut settings = Settings::default();
        let mut state = State::default();
        let cancel = AtomicBool::new(true);
        let rep = Collect(Mutex::new(Vec::new()));
        let job = Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &rep, source: "" };
        assert_eq!(run(job, Mode::Update).unwrap_err(), "Abgebrochen.");
    }
}
