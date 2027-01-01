//! Tauri-Schicht: dünne Befehle über den Kernmodulen.
use crate::core::config::{self, Defaults, Settings};
use crate::core::datadir::{self, DataDir};
use crate::core::mismatch::{self, Report};
use crate::core::pipeline::{self, Job, Outcome, Progress, Reporter};
use crate::core::modlist_source::{self, ServerInfo, Source};
use crate::core::server_status::{self, ServerView};
use crate::core::state::State;
use crate::core::{fsutil, log, mods, ballista, procs, selfupdate, source, steam_paths, teamspeak};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State as TauriState};

struct Inner {
    data: DataDir,
    settings: Settings,
    state: State,
    busy: bool,
    last_report: Option<Report>,
    notice: Option<String>,
    /// Letzte Abfrage des Plugin-Servers (ETag/Last-Modified) oder ihr Fehler.
    ts_remote: Option<Result<teamspeak::Remote, String>>,
    /// Von Hand installiertes Plugin weicht vom Server ab: geprüfter Plugin-Ordner und Version auf dem Server.
    ts_foreign_update: Option<(PathBuf, String)>,
    /// Neuere Fassung von Slingshot auf dem Server (update_check).
    launcher_update: Option<String>,
    /// Letzter Abruf der Quelle für die Statusanzeige (server_check oder Spielen/Aktualisieren): Zusatzfelder der
    /// Mod-API oder der Fehler (ohne Adresse).
    server: Option<Result<Option<ServerInfo>, String>>,
}

pub struct Shared {
    inner: Mutex<Inner>,
    cancel: Arc<AtomicBool>,
    /// Offene Ja/Nein-Frage an den Spieler: hier kommt die Antwort an.
    answer: Mutex<Option<mpsc::Sender<bool>>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[derive(Serialize)]
struct ModRow {
    nr: usize,
    id: String,
    title: String,
    status: String,
    date: String,
}

#[derive(Serialize)]
struct Overview {
    settings: Settings,
    data_dir: String,
    data_fallback: bool,
    data_custom: bool,
    game_dir: Option<String>,
    game_error: Option<String>,
    mods: Vec<ModRow>,
    mods_ready: usize,
    busy: bool,
    game_running: bool,
    steam_running: bool,
    setup_hint: Option<String>,
    from_mismatch: bool,
    last_sync: String,
    notice: Option<String>,
    version: String,
    ts: TsInfo,
    ballista: BallistaInfo,
    /// Neuere Fassung von Slingshot auf dem Server, sonst None.
    update_version: Option<String>,
    /// Die Exe enthält eine Quelle der Modliste (die Adresse selbst geht nie an die Oberfläche).
    source_set: bool,
    /// Serverstatus aus der Mod-API; None = keine Angaben (Steam-Sammlung, altes Sync-JSON, noch nicht abgerufen).
    server: Option<ServerView>,
}

fn server_view(server: &Option<Result<Option<ServerInfo>, String>>) -> Option<ServerView> {
    match server.as_ref()? {
        Ok(Some(info)) => Some(server_status::describe(info, fsutil::now_unix())),
        Ok(None) => None,
        Err(e) => Some(server_status::unavailable(e)),
    }
}

/// TeamSpeak-Stand für Hauptansicht und Einstellungen (ohne Netz; update stammt aus ts_check).
#[derive(Serialize, Default)]
struct TsInfo {
    enabled: bool,
    installed: bool,
    install_dir: String,
    plugins_dir: String,
    /// Grund, warum TeamSpeak nicht gefunden wurde.
    error: String,
    running: bool,
    plugin_ok: bool,
    /// Das Plugin liegt im Ordner, wurde aber nicht von Slingshot installiert (Version unbekannt).
    plugin_foreign: bool,
    plugin_version: String,
    plugin_available: bool,
    installer_available: bool,
    /// Plugin-Server: Some(true) = neue Fassung, Some(false) = aktuell, None = unbekannt.
    update: Option<bool>,
    remote_error: String,
}

fn ts_info(
    settings: &Settings,
    state: &State,
    remote: &Option<Result<teamspeak::Remote, String>>,
    foreign_update: &Option<(PathBuf, String)>,
) -> TsInfo {
    let d = Defaults::embedded();
    let spec = teamspeak::InstallerSpec { url: d.ts3_installer_url, size: d.ts3_installer_size, sha256: d.ts3_installer_sha256 };
    let mut info = TsInfo {
        enabled: settings.ts_enabled,
        plugin_available: !d.ts3_plugin_url.trim().is_empty(),
        installer_available: spec.is_available(),
        ..Default::default()
    };
    if !settings.ts_enabled {
        return info;
    }
    match teamspeak::detect(&settings.ts_dir) {
        Ok(install) => {
            let plugins = install.plugins_dir();
            info.installed = true;
            info.install_dir = install.dir.to_string_lossy().into_owned();
            info.plugins_dir = plugins.to_string_lossy().into_owned();
            info.running = teamspeak::is_running();
            info.plugin_ok = teamspeak::installed_ok(&plugins, &state.teamspeak, false);
            if info.plugin_ok {
                info.plugin_version = state.teamspeak.version.clone();
                match remote {
                    Some(Ok(r)) => info.update = teamspeak::remote_changed(&state.teamspeak, r),
                    Some(Err(e)) => info.remote_error = e.clone(),
                    None => {}
                }
            } else if teamspeak::plugin_file_present(&plugins) {
                info.plugin_foreign = true;
                match remote {
                    Some(Err(e)) => info.remote_error = e.clone(),
                    // Das Ergebnis gilt nur für den Ordner, für den es ermittelt wurde.
                    _ => info.update = foreign_update.as_ref().filter(|(dir, _)| *dir == plugins).map(|_| true),
                }
            }
        }
        Err(e) => info.error = e,
    }
    info
}

/// Ballista-Stand für Hauptansicht und Einstellungen (diese Fassung startet Ballista statt TeamSpeak).
#[derive(Serialize, Default)]
struct BallistaInfo {
    enabled: bool,
    installed: bool,
    exe: String,
    /// Grund, warum Ballista nicht gefunden wurde.
    error: String,
    running: bool,
}

fn ballista_info(settings: &Settings) -> BallistaInfo {
    let mut info = BallistaInfo { enabled: settings.ballista_enabled, ..Default::default() };
    if !settings.ballista_enabled {
        return info;
    }
    match ballista::detect() {
        Ok(exe) => {
            info.installed = true;
            info.exe = exe.to_string_lossy().into_owned();
            info.running = ballista::is_running();
        }
        Err(e) => info.error = e,
    }
    info
}

#[derive(Serialize, Clone)]
struct MismatchInfo {
    time: String,
    server: String,
    count: usize,
    differs: bool,
    pending: bool,
    without_id: Vec<String>,
}

#[derive(Serialize, Clone)]
struct Finished {
    ok: bool,
    message: String,
    warnings: Vec<String>,
    launched: bool,
}

struct EmitReporter(AppHandle);

impl Reporter for EmitReporter {
    fn progress(&self, p: &Progress) {
        let _ = self.0.emit("progress", p);
    }

    /// Zeigt die Frage in der Oberfläche und wartet auf die Antwort (Abbrechen zählt als Nein).
    fn ask(&self, question: &str) -> bool {
        let shared = self.0.state::<Shared>();
        let (tx, rx) = mpsc::channel();
        *shared.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        if self.0.emit("ask", question).is_err() {
            return false;
        }
        loop {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(yes) => return yes,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if shared.cancel.load(Ordering::SeqCst) {
                        shared.answer.lock().unwrap_or_else(|e| e.into_inner()).take();
                        let _ = self.0.emit("ask-closed", ());
                        return false;
                    }
                }
            }
        }
    }
}

fn load_inner(data: DataDir, notice: Option<String>) -> Inner {
    log::init(data.logs_dir());
    let (settings, problem) = config::load(&data.settings_file());
    if let Some(p) = &problem {
        log::error(p);
    }
    if !data.settings_file().exists() {
        let _ = config::save(&data.settings_file(), &settings);
    }
    let state = State::load(&data.state_file());
    Inner { data, settings, state, busy: false, last_report: None, notice: problem.or(notice), ts_remote: None, ts_foreign_update: None, launcher_update: None, server: None }
}

#[tauri::command]
async fn overview(shared: TauriState<'_, Shared>) -> Result<Overview, String> {
    let (settings, state, data, busy, notice, ts_remote, ts_foreign, launcher_update, server) = {
        let g = shared.lock();
        (
            g.settings.clone(),
            g.state.clone(),
            g.data.clone(),
            g.busy,
            g.notice.clone(),
            g.ts_remote.clone(),
            g.ts_foreign_update.clone(),
            g.launcher_update.clone(),
            server_view(&g.server),
        )
    };
    let ts = ts_info(&settings, &state, &ts_remote, &ts_foreign);
    let game = steam_paths::effective_game_dir(&settings.game_dir);
    let content = mods::content_dir(&data.mods_dir());
    let rows: Vec<ModRow> = state
        .modlist
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let m = state.mods.get(id);
            let file_ok = mods::resolve_mod_file(&content.join(id)).is_some();
            let incomplete = file_ok && mods::is_incomplete(&content, id);
            let present = file_ok && !incomplete && m.is_some();
            ModRow {
                nr: i + 1,
                id: id.clone(),
                title: m.map(|m| m.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone()),
                status: if present { "geladen".into() } else if incomplete { "unvollständig".into() } else { "fehlt".into() },
                date: m.map(|m| fsutil::format_date(m.time_updated)).unwrap_or_default(),
            }
        })
        .collect();
    let mods_ready = rows.iter().filter(|r| r.status == "geladen").count();
    let source_set = source::is_set();
    let setup_hint = match (&game, source_set) {
        (Err(e), _) => Some(e.clone()),
        (Ok(_), false) if state.modlist.is_empty() => Some(
            "Diese Fassung von Slingshot enthält keine Quelle für die Modliste. Bitte die aktuelle Fassung vom Projekt Schatten und Licht holen."
                .into(),
        ),
        _ => None,
    };
    Ok(Overview {
        data_dir: data.path.to_string_lossy().into_owned(),
        data_fallback: data.fallback,
        data_custom: data.custom,
        game_dir: game.as_ref().ok().map(|p| p.to_string_lossy().into_owned()),
        game_error: game.err(),
        mods: rows,
        mods_ready,
        busy,
        game_running: pipeline::is_game_running(),
        steam_running: procs::is_running("steam.exe"),
        setup_hint,
        from_mismatch: state.from_mismatch,
        last_sync: fsutil::format_date_time(state.last_sync),
        notice,
        version: env!("CARGO_PKG_VERSION").to_string(),
        ts,
        ballista: ballista_info(&settings),
        update_version: launcher_update,
        settings,
        source_set,
        server,
    })
}

#[tauri::command]
fn save_settings(shared: TauriState<'_, Shared>, settings: Settings) -> Result<(), String> {
    let mut g = shared.lock();
    if g.busy {
        return Err("Bitte warten, bis der laufende Vorgang beendet ist.".into());
    }
    let mut settings = settings;
    settings.character_name = config::clean_character_name(&settings.character_name)?;
    settings.game_dir = settings.game_dir.trim().to_string();
    if !settings.game_dir.is_empty() {
        let dir = PathBuf::from(&settings.game_dir);
        steam_paths::status_message(&dir, steam_paths::check_game_dir(&dir))?;
    }
    // Ballista-Fassung: der TeamSpeak-Ordner ist nicht sichtbar und wird darum nicht geprüft, nur übernommen.
    settings.ts_dir = settings.ts_dir.trim().trim_matches('"').to_string();
    // Der Link wird nur geprüft, wenn die Anbindung an ist; der Ablauf prüft ihn vor jeder Nutzung noch einmal.
    settings.ballista_link = settings.ballista_link.trim().to_string();
    if settings.ballista_enabled {
        settings.ballista_link = ballista::clean_link(&settings.ballista_link)?.unwrap_or_default();
    }
    config::save(&g.data.settings_file(), &settings)?;
    log::info("Einstellungen gespeichert");
    g.settings = settings;
    g.notice = None;
    Ok(())
}

/// Charaktername allein speichern (Abfrage beim ersten Start).
#[tauri::command]
fn set_character_name(shared: TauriState<'_, Shared>, name: String) -> Result<String, String> {
    let name = config::clean_character_name(&name)?;
    if name.is_empty() {
        return Err("Bitte einen Charakternamen eintragen.".into());
    }
    let mut g = shared.lock();
    if g.busy {
        return Err("Bitte warten, bis der laufende Vorgang beendet ist.".into());
    }
    let mut settings = g.settings.clone();
    settings.character_name = name.clone();
    config::save(&g.data.settings_file(), &settings)?;
    log::info("Charaktername gespeichert");
    g.settings = settings;
    Ok(name)
}

#[tauri::command]
fn set_data_dir(shared: TauriState<'_, Shared>, path: Option<String>) -> Result<String, String> {
    let mut g = shared.lock();
    if g.busy {
        return Err("Bitte warten, bis der laufende Vorgang beendet ist.".into());
    }
    // Erst Einstellungen und Stand in den neuen Ordner (falls er noch keine hat), dann die Umleitung umstellen:
    // scheitert das Speichern, bleibt alles beim alten Ordner, auch nach einem Neustart.
    let (base, fallback) = (g.data.base.clone(), g.data.fallback);
    let new = datadir::switch_custom(&base, fallback, path.as_deref(), |new| {
        if !new.settings_file().is_file() {
            config::save(&new.settings_file(), &g.settings)?;
        }
        if !new.state_file().is_file() {
            g.state.save(&new.state_file())?;
        }
        Ok(())
    })?;
    let path = new.path.to_string_lossy().into_owned();
    *g = load_inner(new, None);
    log::info(&format!("Datenordner: {path}"));
    Ok(path)
}

#[tauri::command]
async fn detect_game() -> Result<String, String> {
    steam_paths::detect_game_dir().map(|p| p.to_string_lossy().into_owned())
}

/// Vorgänge, die im Hintergrund laufen (immer nur einer zur Zeit).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Task {
    Join,
    Launch,
    Update,
    TsPlugin,
    TsInstaller,
    SelfUpdate,
}

#[tauri::command]
fn start(app: AppHandle, shared: TauriState<'_, Shared>, mode: String) -> Result<(), String> {
    let task = match mode.as_str() {
        "join" => Task::Join,
        "launch" => Task::Launch,
        "update" => Task::Update,
        _ => return Err("Unbekannter Vorgang.".into()),
    };
    spawn_task(app, &shared, task)
}

/// Knopf "Plugin jetzt prüfen/installieren".
#[tauri::command]
fn ts_plugin(app: AppHandle, shared: TauriState<'_, Shared>) -> Result<(), String> {
    spawn_task(app, &shared, Task::TsPlugin)
}

/// Knopf "TeamSpeak 3 installieren".
#[tauri::command]
fn ts_installer(app: AppHandle, shared: TauriState<'_, Shared>) -> Result<(), String> {
    spawn_task(app, &shared, Task::TsInstaller)
}

/// Lädt das neueste Setup von Slingshot, startet es und beendet Slingshot (nach Zustimmung in der Oberfläche).
#[tauri::command]
fn self_update(app: AppHandle, shared: TauriState<'_, Shared>, version: String) -> Result<(), String> {
    spawn_task_with(app, &shared, Task::SelfUpdate, Some(version))
}

/// Sucht auf dem Server des Projekts nach einer neueren Fassung von Slingshot; das Ergebnis steht danach in overview.
#[tauri::command]
async fn update_check(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let url = Defaults::embedded().launcher_update_url;
    if url.trim().is_empty() {
        return Ok(());
    }
    let found = tauri::async_runtime::spawn_blocking(move || selfupdate::check(&url, env!("CARGO_PKG_VERSION")))
        .await
        .map_err(|e| e.to_string())?;
    match found {
        Ok(update) => {
            if let Some(u) = &update {
                log::info(&format!("Update für Slingshot gefunden: {} ({})", u.version, u.file));
            }
            shared.lock().launcher_update = update.map(|u| u.version);
        }
        Err(e) => log::info(&format!("Update-Suche: {e}")),
    }
    Ok(())
}

/// Antwort auf eine Frage aus dem laufenden Vorgang.
#[tauri::command]
fn answer(shared: TauriState<'_, Shared>, yes: bool) {
    if let Some(tx) = shared.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.send(yes);
    }
}

/// Fragt den Plugin-Server billig (HEAD), ob es eine neue Fassung gibt; das Ergebnis steht danach in overview.
#[tauri::command]
async fn ts_check(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let enabled = shared.lock().settings.ts_enabled;
    let url = Defaults::embedded().ts3_plugin_url;
    if !enabled || url.trim().is_empty() {
        return Ok(());
    }
    let remote = tauri::async_runtime::spawn_blocking(move || teamspeak::head(&url)).await.map_err(|e| e.to_string())?;
    if let Err(e) = &remote {
        log::info(&format!("TeamSpeak-Plugin-Server: {e}"));
    }
    let reachable = remote.is_ok();
    shared.lock().ts_remote = Some(remote);
    if !reachable {
        return Ok(());
    }
    // Von Hand installiertes Plugin (Slingshot kennt es nicht): einmal mit dem Paket auf dem Server abgleichen.
    let plugins = {
        let g = shared.lock();
        if g.busy {
            return Ok(());
        }
        match teamspeak::detect(&g.settings.ts_dir) {
            Ok(install) => {
                let dir = install.plugins_dir();
                (!teamspeak::installed_ok(&dir, &g.state.teamspeak, false) && teamspeak::plugin_file_present(&dir)).then_some(dir)
            }
            Err(_) => None,
        }
    };
    let Some(plugins) = plugins else {
        shared.lock().ts_foreign_update = None;
        return Ok(());
    };
    let url = Defaults::embedded().ts3_plugin_url;
    let dir = plugins.clone();
    let compared = tauri::async_runtime::spawn_blocking(move || teamspeak::compare_foreign(&url, &dir)).await.map_err(|e| e.to_string())?;
    let mut g = shared.lock();
    // Hat sich inzwischen etwas geändert (Vorgang läuft oder lief, anderer Ordner, Plugin schon gemerkt), gilt das
    // Ergebnis nicht mehr; die nächste Prüfung bringt ein neues.
    let still_foreign = !g.busy
        && teamspeak::detect(&g.settings.ts_dir).is_ok_and(|i| i.plugins_dir() == plugins)
        && !teamspeak::installed_ok(&plugins, &g.state.teamspeak, false);
    if !still_foreign {
        return Ok(());
    }
    match compared {
        Ok(Ok(adopted)) => {
            log::info(&format!("TeamSpeak-Plugin {} war schon installiert und ist aktuell", adopted.version));
            // Die Übersicht vergleicht mit denselben Kennungen, mit denen das Paket geladen wurde.
            g.ts_remote = Some(Ok(teamspeak::Remote { etag: adopted.etag.clone(), last_modified: adopted.last_modified.clone() }));
            g.state.teamspeak = adopted;
            g.ts_foreign_update = None;
            let file = g.data.state_file();
            if let Err(e) = g.state.save(&file) {
                log::error(&e);
            }
        }
        Ok(Err(version)) => {
            log::info(&format!("TeamSpeak-Plugin ist installiert, auf dem Server liegt Fassung {version}"));
            g.ts_foreign_update = Some((plugins, version));
        }
        Err(e) => {
            // Nicht geprüft: kein altes Ergebnis stehen lassen und in der Anzeige sagen, dass der Abgleich fehlt.
            log::info(&format!("TeamSpeak-Plugin-Abgleich: {e}"));
            g.ts_foreign_update = None;
            g.ts_remote = Some(Err(e));
        }
    }
    Ok(())
}

/// Holt den Serverstatus von der eingebauten Quelle (nur JSON, z. B. Mod-API); das Ergebnis steht danach in overview.
#[tauri::command]
async fn server_check(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let url = source::url();
    if !matches!(modlist_source::classify(&url), Ok(Source::Json(_))) {
        shared.lock().server = None;
        return Ok(());
    }
    let result = tauri::async_runtime::spawn_blocking(move || modlist_source::fetch(&url).map(|l| l.server))
        .await
        .map_err(|e| e.to_string())?;
    let mut g = shared.lock();
    if let Err(e) = &result {
        // Fehler nur beim ersten Auftreten protokollieren (die Abfrage läuft regelmäßig); ohne Adresse.
        if !matches!(&g.server, Some(Err(old)) if old == e) {
            log::info(&format!("Serverstatus: {e}"));
        }
    }
    g.server = Some(result);
    Ok(())
}

fn spawn_task(app: AppHandle, shared: &Shared, task: Task) -> Result<(), String> {
    spawn_task_with(app, shared, task, None)
}

/// confirmed: beim Update von Slingshot die vom Spieler bestätigte Fassung; sie gehört genau diesem Auftrag.
fn spawn_task_with(app: AppHandle, shared: &Shared, task: Task, confirmed: Option<String>) -> Result<(), String> {
    let (data, mut settings, mut state) = {
        let mut g = shared.lock();
        if g.busy {
            return Err("Es läuft bereits ein Vorgang.".into());
        }
        g.busy = true;
        (g.data.clone(), g.settings.clone(), g.state.clone())
    };
    let cancel = shared.cancel.clone();
    cancel.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        log::info(match task {
            Task::Join => "Beitreten gedrückt",
            Task::Launch => "Starten gedrückt",
            Task::Update => "Nur aktualisieren gedrückt",
            Task::TsPlugin => "TeamSpeak-Plugin prüfen gedrückt",
            Task::TsInstaller => "TeamSpeak 3 installieren gedrückt",
            Task::SelfUpdate => "Slingshot aktualisieren bestätigt",
        });
        let reporter = EmitReporter(app.clone());
        let source_url = source::url();
        let job =
            Job { data: &data, settings: &mut settings, state: &mut state, cancel: &cancel, reporter: &reporter, source: &source_url };
        let result: Result<Outcome, String> = match task {
            Task::Join => pipeline::run(job, pipeline::Mode::Join),
            Task::Launch => pipeline::run(job, pipeline::Mode::Launch),
            Task::Update => pipeline::run(job, pipeline::Mode::Update),
            Task::TsPlugin => pipeline::run_teamspeak_plugin(job),
            Task::TsInstaller => pipeline::run_teamspeak_installer(job),
            Task::SelfUpdate => pipeline::run_self_update(job, confirmed.as_deref()),
        };
        let quit = result.as_ref().is_ok_and(|o| o.quit);
        let shared = app.state::<Shared>();
        {
            let mut g = shared.lock();
            if let Ok(o) = &result {
                if o.settings_changed {
                    let _ = config::save(&data.settings_file(), &settings);
                }
                if let (Some(fetched), true) = (&o.source, matches!(modlist_source::classify(&source_url), Ok(Source::Json(_)))) {
                    g.server = Some(fetched.clone());
                }
            }
            g.settings = settings;
            g.state = state;
            g.busy = false;
        }
        let finished = match result {
            Ok(o) => {
                log::info(&o.message);
                for w in &o.warnings {
                    log::info(&format!("Hinweis: {w}"));
                }
                Finished { ok: true, message: o.message, warnings: o.warnings, launched: o.launched }
            }
            Err(e) => {
                log::error(&e);
                Finished { ok: false, message: e, warnings: Vec::new(), launched: false }
            }
        };
        let launched = finished.launched;
        let _ = app.emit("finished", finished);
        if quit {
            // Das Setup läuft (ohne Seiten; ein noch laufendes Slingshot beendet es selbst): gleich Platz machen.
            std::thread::sleep(Duration::from_millis(300));
            app.exit(0);
            return;
        }
        if launched {
            watch_game(app);
        }
    });
    Ok(())
}

/// Wartet, bis das Spiel läuft und wieder beendet ist, und meldet das Ende an die Oberfläche.
fn watch_game(app: AppHandle) {
    let started = Instant::now();
    let mut seen = false;
    loop {
        std::thread::sleep(Duration::from_secs(4));
        if pipeline::is_game_running() {
            seen = true;
        } else if seen || started.elapsed() > Duration::from_secs(120) {
            break;
        }
    }
    log::info(if seen { "Spiel beendet" } else { "Spielprozess nicht gefunden" });
    let _ = app.emit("game-exited", seen);
}

#[tauri::command]
fn cancel(shared: TauriState<'_, Shared>) {
    shared.cancel.store(true, Ordering::SeqCst);
    log::info("Abbrechen gedrückt");
}

#[tauri::command]
async fn check_mismatch(shared: TauriState<'_, Shared>) -> Result<Option<MismatchInfo>, String> {
    let (game_dir, state) = {
        let g = shared.lock();
        (g.settings.game_dir.clone(), g.state.clone())
    };
    let Ok(game) = steam_paths::effective_game_dir(&game_dir) else { return Ok(None) };
    let report = tauri::async_runtime::spawn_blocking(move || mismatch::find_newest(&mismatch::client_log_dir(&game), 10))
        .await
        .map_err(|e| e.to_string())?;
    let Some(report) = report else {
        shared.lock().last_report = None;
        return Ok(None);
    };
    let list = report.modlist();
    let time = report.time.unwrap_or(0);
    let info = MismatchInfo {
        time: fsutil::format_date_time(time),
        server: report.server.clone(),
        count: list.len(),
        differs: list != state.modlist,
        pending: state.is_mismatch_pending(time, &list),
        without_id: report.entries_without_id(),
    };
    shared.lock().last_report = Some(report);
    Ok(Some(info))
}

#[tauri::command]
fn apply_mismatch(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let mut g = shared.lock();
    if g.busy {
        return Err("Bitte warten, bis der laufende Vorgang beendet ist.".into());
    }
    let report = g.last_report.clone().ok_or("Kein Mod-Mismatch im Spiel-Log gefunden.")?;
    let list = report.modlist();
    if list.is_empty() {
        return Err("Der Mismatch enthält keine Workshop-IDs.".into());
    }
    g.state.apply_mismatch(list.clone(), report.time.unwrap_or(0), &report.server);
    let path = g.data.state_file();
    g.state.save(&path)?;
    log::info(&format!("Liste aus Mismatch übernommen ({} Mods, Server {})", list.len(), report.server));
    Ok(())
}

#[tauri::command]
fn dismiss_mismatch(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let mut g = shared.lock();
    let time = g.last_report.as_ref().and_then(|r| r.time).unwrap_or_else(fsutil::now_unix);
    g.state.handled_mismatch_time = g.state.handled_mismatch_time.max(time);
    let path = g.data.state_file();
    g.state.save(&path)
}

fn open_with_explorer(target: &str) -> Result<(), String> {
    Command::new("explorer.exe").arg(target).spawn().map(|_| ()).map_err(|e| format!("Explorer kann nicht geöffnet werden: {e}"))
}

#[tauri::command]
fn open_logs(shared: TauriState<'_, Shared>) -> Result<(), String> {
    let dir = shared.lock().data.logs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    open_with_explorer(&dir.to_string_lossy())
}

/// Öffnet einen der fest eingebauten Links (Discord, Website) im Standardbrowser.
#[tauri::command]
fn open_link(which: String) -> Result<(), String> {
    let d = crate::core::config::Defaults::embedded();
    let url = match which.as_str() {
        "discord" => d.discord_url,
        "website" => d.website_url,
        _ => String::new(),
    };
    if !url.starts_with("https://") {
        return Err("Für diesen Link ist keine Adresse hinterlegt.".into());
    }
    open_with_explorer(&url)
}

#[tauri::command]
fn start_steam() -> Result<(), String> {
    open_with_explorer("steam://open/main")
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(PathBuf::from))
                .unwrap_or_else(std::env::temp_dir);
            let data = datadir::resolve(&exe_dir);
            let notice = data.fallback.then(|| {
                format!(
                    "Der Programmordner ist nicht beschreibbar; die Daten liegen in {}.",
                    data.path.display()
                )
            });
            let inner = load_inner(data, notice);
            log::info(&format!("Start, Version {}, Datenordner {}", env!("CARGO_PKG_VERSION"), inner.data.path.display()));
            app.manage(Shared { inner: Mutex::new(inner), cancel: Arc::new(AtomicBool::new(false)), answer: Mutex::new(None) });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let shared = window.state::<Shared>();
                if shared.lock().busy {
                    // Laufenden Download (steamroom oder steamcmd) sauber beenden, dann schließen.
                    api.prevent_close();
                    shared.cancel.store(true, Ordering::SeqCst);
                    let app = window.app_handle().clone();
                    std::thread::spawn(move || {
                        let started = Instant::now();
                        while app.state::<Shared>().lock().busy && started.elapsed() < Duration::from_secs(15) {
                            std::thread::sleep(Duration::from_millis(200));
                        }
                        app.exit(0);
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            save_settings,
            set_character_name,
            set_data_dir,
            detect_game,
            start,
            cancel,
            check_mismatch,
            apply_mismatch,
            dismiss_mismatch,
            open_logs,
            open_link,
            start_steam,
            ts_plugin,
            ts_installer,
            self_update,
            update_check,
            ts_check,
            server_check,
            answer
        ])
        .run(tauri::generate_context!())
        .expect("Fehler beim Start von Tauri");
}
