//! TeamSpeak 3: Programm erkennen, Plugin des Projekts installieren und aktuell halten, TeamSpeak starten und
//! verbinden, offiziellen Installer laden und prüfen.
//!
//! Alles, was ein echtes TeamSpeak braucht, läuft über den Trait [Client] und eingespeiste Pfade, damit die Logik mit
//! Temp-Ordnern testbar ist.
use crate::core::{http, log, procs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const CLIENT_EXE: &str = "ts3client_win64.exe";
pub const DEFAULT_INSTALL_DIR: &str = r"C:\Program Files\TeamSpeak 3 Client";
/// Obergrenze für das Plugin-Paket (Download) und seinen entpackten Inhalt.
pub const PLUGIN_MAX_BYTES: u64 = 30 * 1024 * 1024;
const UNPACKED_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// So lange darf TeamSpeak zum Schließen brauchen.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(15);
pub const CLOSE_QUESTION: &str =
    "TeamSpeak muss für das Plugin-Update geschlossen werden. Jetzt schließen und aktualisieren?";
pub const FIRST_INSTALL_HINT: &str = "Das TeamSpeak-Plugin wurde installiert. Bitte in TeamSpeak unter Extras → Optionen → Addons prüfen, dass \"Conan Exiles\" aktiviert ist, und die Warnung zum nicht signierten Plugin bestätigen.";
/// Eigener Arbeitsordner für neue Dateien und die Sicherungen eines Updates.
const UPDATE_DIR: &str = ".sul-update";
const NEW_SUFFIX: &str = ".sul-new";

// ---------------------------------------------------------------------------------------------------------------
// Erkennen
// ---------------------------------------------------------------------------------------------------------------

/// Gefundene Installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// Programmordner (enthält ts3client_win64.exe).
    pub dir: PathBuf,
    /// Einstellungsordner (enthält plugins\).
    pub config_dir: PathBuf,
}

impl Install {
    pub fn exe(&self) -> PathBuf {
        self.dir.join(CLIENT_EXE)
    }
    pub fn plugins_dir(&self) -> PathBuf {
        self.config_dir.join("plugins")
    }
}

/// Ein Kandidat für den Programmordner, mit dem Registry-Wert ConfigLocation, falls bekannt.
pub type Candidate = (PathBuf, Option<String>);

pub fn is_install_dir(dir: &Path) -> bool {
    dir.join(CLIENT_EXE).is_file()
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    norm(a) == norm(b)
}

/// Wählt den Programmordner: die Einstellung (muss gültig sein), sonst den ersten gültigen Kandidaten.
pub fn pick_install(setting: &str, candidates: &[Candidate]) -> Result<Candidate, String> {
    let setting = setting.trim().trim_matches('"');
    if !setting.is_empty() {
        let dir = PathBuf::from(setting);
        if !is_install_dir(&dir) {
            return Err(format!("Im Ordner {} wurde TeamSpeak 3 ({CLIENT_EXE}) nicht gefunden.", dir.display()));
        }
        let loc = candidates.iter().find(|(d, l)| l.is_some() && same_path(d, &dir)).and_then(|(_, l)| l.clone());
        return Ok((dir, loc));
    }
    let found = candidates.iter().find(|(d, _)| is_install_dir(d)).cloned();
    let Some((dir, loc)) = found else { return Err("TeamSpeak 3 ist nicht installiert.".into()) };
    // ConfigLocation steht nur am Registry-Eintrag; beim Fund über Protokoll oder Standardordner dort nachsehen.
    let loc = loc.or_else(|| candidates.iter().find(|(d, l)| l.is_some() && same_path(d, &dir)).and_then(|(_, l)| l.clone()));
    Ok((dir, loc))
}

/// Programm aus einem Befehl wie "C:\...\ts3client_win64.exe" -- "%1" (ts3server-Protokoll).
pub fn exe_from_command(cmd: &str) -> Option<PathBuf> {
    let cmd = cmd.trim();
    let path = if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next()?.to_string()
    } else {
        let lower = cmd.to_ascii_lowercase();
        let end = lower.find(".exe")? + 4;
        cmd[..end].to_string()
    };
    let path = path.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Einstellungsordner nach ConfigLocation: "1" = im Programmordner unter config, sonst %APPDATA%\TS3Client.
/// Fehlt der Wert, gilt %APPDATA%\TS3Client, außer es gibt nur eine portable Einstellung im Programmordner.
pub fn config_dir_for(install_dir: &Path, config_location: Option<&str>, appdata: Option<&Path>) -> PathBuf {
    let portable = install_dir.join("config");
    let Some(appdata) = appdata else { return portable };
    let roaming = appdata.join("TS3Client");
    match config_location.map(str::trim) {
        Some("1") => portable,
        Some(_) => roaming,
        None if portable.join("settings.db").is_file() && !roaming.exists() => portable,
        None => roaming,
    }
}

#[cfg(windows)]
mod registry {
    use super::Candidate;
    use std::path::PathBuf;
    use winreg::enums::{HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::{HKEY, RegKey};

    const KEY: &str = r"SOFTWARE\TeamSpeak 3 Client";

    fn read(hive: HKEY, flags: u32) -> Option<Candidate> {
        let k = RegKey::predef(hive).open_subkey_with_flags(KEY, KEY_READ | flags).ok()?;
        let dir: String = k.get_value("").ok()?;
        let dir = dir.trim().trim_matches('"').to_string();
        if dir.is_empty() {
            return None;
        }
        let loc = k
            .get_value::<String, _>("ConfigLocation")
            .ok()
            .or_else(|| k.get_value::<u32, _>("ConfigLocation").ok().map(|v| v.to_string()));
        Some((PathBuf::from(dir), loc))
    }

    pub fn candidates() -> Vec<Candidate> {
        let mut out: Vec<Candidate> = [
            (HKEY_CURRENT_USER, 0),
            (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
            (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        ]
        .into_iter()
        .filter_map(|(hive, flags)| read(hive, flags))
        .collect();
        let protocol: Option<String> = RegKey::predef(HKEY_CLASSES_ROOT)
            .open_subkey(r"ts3server\shell\open\command")
            .ok()
            .and_then(|k| k.get_value("").ok());
        if let Some(dir) = protocol.as_deref().and_then(super::exe_from_command).and_then(|p| p.parent().map(PathBuf::from)) {
            out.push((dir, None));
        }
        out
    }
}

/// Alle Orte, an denen TeamSpeak 3 liegen kann, in der Reihenfolge Registry (HKCU, HKLM 64/32 Bit), Protokoll,
/// Standardordner.
pub fn system_candidates() -> Vec<Candidate> {
    #[cfg(windows)]
    let mut out = registry::candidates();
    #[cfg(not(windows))]
    let mut out: Vec<Candidate> = Vec::new();
    out.push((PathBuf::from(DEFAULT_INSTALL_DIR), None));
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        out.push((PathBuf::from(pf).join("TeamSpeak 3 Client"), None));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        out.push((PathBuf::from(local).join("Programs").join("TeamSpeak 3 Client"), None));
    }
    out
}

/// Sucht TeamSpeak 3 auf diesem Rechner (Einstellung, Registry, Protokoll, Standardordner).
pub fn detect(setting: &str) -> Result<Install, String> {
    let candidates = system_candidates();
    let (dir, loc) = pick_install(setting, &candidates)?;
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    let config_dir = config_dir_for(&dir, loc.as_deref(), appdata.as_deref());
    Ok(Install { dir, config_dir })
}

pub fn is_running() -> bool {
    procs::is_running(CLIENT_EXE)
}

// ---------------------------------------------------------------------------------------------------------------
// Starten, Verbinden, Schließen
// ---------------------------------------------------------------------------------------------------------------

/// Standard-Port von TeamSpeak 3.
const DEFAULT_PORT: u16 = 9987;

/// Verbindungs-Link ts3server://<server>?port=9987[&nickname=<name>]. Im Servernamen sind nur Buchstaben, Ziffern,
/// Punkt, Bindestrich und Doppelpunkt erlaubt; steht dort schon ein Port (host:port), entfällt port=. Der Name wird
/// vollständig prozentkodiert (alles außer ASCII-Buchstaben und -Ziffern), ein leerer Name entfällt.
pub fn connect_url(server: &str, nickname: &str) -> Option<String> {
    let s = server.trim();
    let ok = !s.is_empty() && s.len() <= 253 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    if !ok {
        return None;
    }
    let mut query = Vec::new();
    if !s.contains(':') {
        query.push(format!("port={DEFAULT_PORT}"));
    }
    let nick = nickname.trim();
    if !nick.is_empty() {
        query.push(format!("nickname={}", percent_encode(nick)));
    }
    Some(if query.is_empty() { format!("ts3server://{s}") } else { format!("ts3server://{s}?{}", query.join("&")) })
}

/// Prozentkodierung der UTF-8-Bytes; nur ASCII-Buchstaben und -Ziffern bleiben stehen.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Steuerung von TeamSpeak (echt oder im Test nachgebildet).
pub trait Client {
    fn is_running(&self) -> bool;
    /// Bittet TeamSpeak, sich zu beenden (kein hartes Beenden); true, wenn es innerhalb von timeout beendet ist.
    fn close(&self, timeout: Duration) -> bool;
    /// Startet TeamSpeak, optional mit Verbindungs-Link. Wartet nicht.
    fn start(&self, connect: Option<&str>) -> Result<(), String>;
}

/// Das echte TeamSpeak.
pub struct System {
    pub exe: PathBuf,
}

impl Client for System {
    fn is_running(&self) -> bool {
        is_running()
    }

    fn close(&self, timeout: Duration) -> bool {
        // taskkill ohne /F schickt den Fenstern die Bitte zu schließen (WM_CLOSE), wie das Schließen von Hand.
        let mut cmd = Command::new("taskkill");
        cmd.args(["/IM", CLIENT_EXE]);
        procs::no_window(&mut cmd);
        if let Err(e) = cmd.output() {
            log::error(&format!("TeamSpeak schließen: {e}"));
            return false;
        }
        let started = Instant::now();
        while started.elapsed() < timeout {
            std::thread::sleep(Duration::from_millis(400));
            if !is_running() {
                return true;
            }
        }
        !is_running()
    }

    fn start(&self, connect: Option<&str>) -> Result<(), String> {
        if !self.exe.is_file() {
            return Err(format!("{} wurde nicht gefunden", self.exe.display()));
        }
        // ts3client_win64.exe verlangt im Manifest uiAccess="true": ein direkter Start (CreateProcess) scheitert dann mit
        // "erfordert erhöhte Rechte" (Fehler 740). Über die Windows-Shell startet es wie per Doppelklick.
        shell_open(&self.exe, connect, self.exe.parent())
    }
}

/// Öffnet eine Datei über die Windows-Shell (ShellExecuteW, Verb "open"), wie ein Doppelklick im Explorer.
#[cfg(windows)]
pub fn shell_open(file: &Path, params: Option<&str>, dir: Option<&Path>) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(hwnd: *mut core::ffi::c_void, op: *const u16, file: *const u16, params: *const u16, dir: *const u16, show: i32) -> isize;
    }
    let wide = |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let op = wide(std::ffi::OsStr::new("open"));
    let file_w = wide(file.as_os_str());
    let params_w = params.map(|p| wide(std::ffi::OsStr::new(p)));
    let dir_w = dir.map(|d| wide(d.as_os_str()));
    const SW_SHOWNORMAL: i32 = 1;
    // SAFETY: alle Zeiger zeigen auf nullterminierte UTF-16-Puffer, die bis nach dem Aufruf leben, oder sind null.
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            dir_w.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    if rc > 32 {
        Ok(())
    } else {
        Err(format!("Windows konnte {} nicht starten (Fehler {rc})", file.display()))
    }
}

#[cfg(not(windows))]
pub fn shell_open(file: &Path, params: Option<&str>, dir: Option<&Path>) -> Result<(), String> {
    let mut cmd = Command::new(file);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    if let Some(p) = params {
        cmd.arg(p);
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------------------------------------------
// Plugin
// ---------------------------------------------------------------------------------------------------------------

/// Eine installierte Plugin-Datei.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstalledFile {
    /// Pfad relativ zum Plugin-Ordner, mit "/" getrennt.
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// Gemerkter Stand des Plugins (state.json).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    /// Version aus package.ini des installierten Pakets.
    pub version: String,
    pub etag: String,
    pub last_modified: String,
    /// SHA-256 des Pakets (.ts3_plugin), falls der Server keine ETag/Last-Modified liefert.
    pub package_sha256: String,
    /// Plugin-Ordner, in den installiert wurde.
    pub plugins_dir: String,
    pub files: Vec<InstalledFile>,
    /// Der Hinweis nach der ersten Installation wurde gezeigt.
    pub hint_shown: bool,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    sha256_reader(&mut f).ok()
}

/// SHA-256 eines Lesers in Blöcken (sha2 0.11 hat kein io::Write mehr).
fn sha256_reader(r: &mut impl Read) -> std::io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

fn rel_to_path(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(dir.to_path_buf(), |p, part| p.join(part))
}

/// Datei des Plugins von Schatten und Licht im Plugin-Ordner.
pub const PLUGIN_FILE: &str = "conan_exiles.dll";

/// Liegt das Plugin im Ordner, auch wenn Slingshot es nicht selbst installiert hat (z. B. per Doppelklick auf das Paket)?
pub fn plugin_file_present(plugins_dir: &Path) -> bool {
    plugins_dir.join(PLUGIN_FILE).is_file()
}

/// Stimmen alle Dateien des Pakets schon mit dem Ordner überein, wird das Plugin als installiert übernommen
/// (kein Kopieren, kein Schließen von TeamSpeak). Vergleicht jede Datei des Pakets genau einmal mit dem Ordner: Ok(Some(Stand)) = alles gleich, Ok(None) = eine Datei
/// fehlt oder ist anders, Err = eine Datei ließ sich nicht lesen (kein bestätigter Unterschied).
pub fn compare_package(plugins_dir: &Path, package: &Package, remote: &Remote, package_sha: &str) -> Result<Option<PluginState>, String> {
    if package.files.is_empty() {
        return Ok(None);
    }
    let mut files = Vec::new();
    for (rel, data) in &package.files {
        let path = rel_to_path(plugins_dir, rel);
        let mut f = match fs::File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{} kann nicht gelesen werden: {e}", path.display())),
        };
        let have = sha256_reader(&mut f).map_err(|e| format!("{} kann nicht gelesen werden: {e}", path.display()))?;
        let sha = sha256_hex(data);
        if have != sha {
            return Ok(None);
        }
        files.push(InstalledFile { path: rel.clone(), size: data.len() as u64, sha256: sha });
    }
    Ok(Some(PluginState {
        version: package.info.version.clone(),
        etag: remote.etag.clone(),
        last_modified: remote.last_modified.clone(),
        package_sha256: package_sha.to_string(),
        plugins_dir: plugins_dir.to_string_lossy().into_owned(),
        files,
        hint_shown: true,
    }))
}

/// Abgleich eines fremd installierten Plugins mit dem Server: Ok(Ok(Stand)) = gleich wie auf dem Server (übernehmen),
/// Ok(Err(Version)) = auf dem Server liegt eine andere Fassung.
pub fn compare_foreign(url: &str, plugins_dir: &Path) -> Result<Result<PluginState, String>, String> {
    // Kennungen (ETag/Last-Modified) aus derselben Antwort wie die Dateien, damit beides zur selben Fassung gehört.
    let resp = http::get(url)?;
    let h = |name: &str| resp.header(name).unwrap_or("").trim().to_string();
    let remote = Remote { etag: h("ETag"), last_modified: h("Last-Modified") };
    let mut bytes = Vec::new();
    resp.into_reader().take(PLUGIN_MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("Antwort unvollständig: {e}"))?;
    if bytes.len() as u64 > PLUGIN_MAX_BYTES {
        return Err("Antwort ist zu groß.".into());
    }
    let package = read_package(&bytes)?;
    Ok(compare_package(plugins_dir, &package, &remote, &sha256_hex(&bytes))?.ok_or(package.info.version))
}

/// Ist das gemerkte Plugin vollständig und unverändert in diesem Ordner? Mit check_hash auch die Prüfsummen.
pub fn installed_ok(plugins_dir: &Path, st: &PluginState, check_hash: bool) -> bool {
    !st.version.is_empty()
        && !st.files.is_empty()
        && same_path(Path::new(&st.plugins_dir), plugins_dir)
        && st.files.iter().all(|f| {
            let p = rel_to_path(plugins_dir, &f.path);
            fs::metadata(&p).map(|m| m.is_file() && m.len() == f.size).unwrap_or(false)
                && (!check_hash || sha256_file(&p).as_deref() == Some(f.sha256.as_str()))
        })
}

/// Angaben aus package.ini.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageInfo {
    pub name: String,
    pub version: String,
    pub platforms: Vec<String>,
}

pub fn parse_package_ini(text: &str) -> PackageInfo {
    let mut info = PackageInfo::default();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('"').trim().to_string();
        match key.trim().to_ascii_lowercase().as_str() {
            "name" => info.name = value,
            "version" => info.version = value,
            "platforms" => {
                info.platforms = value.split([',', ' ', ';']).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect()
            }
            _ => {}
        }
    }
    info
}

/// Geprüfter Inhalt eines Plugin-Pakets: nur Dateien unter plugins/, Pfade relativ zum Plugin-Ordner.
#[derive(Debug)]
pub struct Package {
    pub info: PackageInfo,
    pub files: Vec<(String, Vec<u8>)>,
}

/// Prüft den Pfad eines Eintrags unter plugins/ und gibt ihn relativ zum Plugin-Ordner zurück.
fn plugin_rel_path(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    let rest = if name.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("plugins/")) { &name[8..] } else { return None };
    if rest.is_empty() || rest.ends_with('/') {
        return None;
    }
    let p = Path::new(rest);
    let parts_ok = p.components().all(|c| matches!(c, Component::Normal(_)));
    let chars_ok = !rest.contains(':') && rest.split('/').all(|s| !s.is_empty() && s != "." && s != "..");
    (parts_ok && chars_ok).then(|| rest.to_string())
}

/// Liest und prüft ein Plugin-Paket (.ts3_plugin = Zip mit package.ini und plugins/...).
pub fn read_package(bytes: &[u8]) -> Result<Package, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("kein gültiges Paket ({e})"))?;
    let mut ini = None;
    let mut files = Vec::new();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Paket beschädigt ({e})"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| format!("Paket beschädigt ({e})"))?.to_string();
        let is_ini = name.eq_ignore_ascii_case("package.ini");
        let rel = plugin_rel_path(&name);
        if !is_ini && rel.is_none() {
            if name.replace('\\', "/").to_ascii_lowercase().starts_with("plugins/") {
                return Err(format!("unzulässiger Pfad im Paket: {name}"));
            }
            continue;
        }
        let mut data = Vec::new();
        (&mut entry).take(UNPACKED_MAX_BYTES - total + 1).read_to_end(&mut data).map_err(|e| format!("Paket beschädigt ({e})"))?;
        total += data.len() as u64;
        if total > UNPACKED_MAX_BYTES {
            return Err("Paket ist entpackt zu groß".into());
        }
        if is_ini {
            ini = Some(String::from_utf8_lossy(&data).into_owned());
        } else if let Some(rel) = rel {
            files.push((rel, data));
        }
    }
    let info = parse_package_ini(&ini.ok_or("package.ini fehlt")?);
    if info.version.is_empty() {
        return Err("package.ini nennt keine Version".into());
    }
    if !info.platforms.iter().any(|p| p == "win64") {
        return Err("das Paket ist nicht für Windows 64 Bit (Platforms ohne win64)".into());
    }
    if !files.iter().any(|(p, _)| p.to_ascii_lowercase().ends_with(".dll")) {
        return Err("das Paket enthält keine Plugin-DLL unter plugins/".into());
    }
    Ok(Package { info, files })
}

/// Installiert ohne Abbruchsignal.
pub fn install_files(plugins_dir: &Path, files: &[(String, Vec<u8>)]) -> Result<Vec<InstalledFile>, String> {
    install_checked(plugins_dir, files, &AtomicBool::new(false)).map_err(|e| e.message)
}

#[derive(Debug)]
struct InstallError {
    message: String,
    rollback_failed: bool,
}

/// Erst alle Dateien bereitstellen. Ab dem ersten Tausch nur noch ganz abschließen oder zurückrollen.
fn install_checked(plugins_dir: &Path, files: &[(String, Vec<u8>)], cancel: &AtomicBool) -> Result<Vec<InstalledFile>, InstallError> {
    let work = plugins_dir.join(UPDATE_DIR);
    // Nie eine fremde oder nach einem Fehler übrig gebliebene Sicherung überschreiben.
    fs::create_dir_all(plugins_dir).and_then(|_| fs::create_dir(&work)).map_err(|e| InstallError {
        message: format!("Arbeitsordner {} kann nicht angelegt werden: {e}", work.display()),
        rollback_failed: true,
    })?;
    let mut undo: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let result = (|| -> Result<Vec<InstalledFile>, String> {
        let mut staged = Vec::new();
        let mut installed = Vec::new();
        for (i, (rel, data)) in files.iter().enumerate() {
            if rel.split('/').next().is_some_and(|s| s.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(UPDATE_DIR)) {
                return Err(format!("Reservierter Pfad im Paket: {rel}"));
            }
            let target = rel_to_path(plugins_dir, rel);
            let tmp = work.join(format!("{i}{NEW_SUFFIX}"));
            fs::create_dir_all(target.parent().unwrap_or(plugins_dir))
                .and_then(|_| fs::File::create_new(&tmp))
                .and_then(|mut f| f.write_all(data).and_then(|_| f.sync_all()))
                .map_err(|e| format!("{} kann nicht geschrieben werden: {e}", tmp.display()))?;
            staged.push((target, tmp));
            installed.push(InstalledFile { path: rel.clone(), size: data.len() as u64, sha256: sha256_hex(data) });
        }
        if cancel.load(Ordering::SeqCst) {
            return Err("Abgebrochen.".into());
        }
        for (i, (target, tmp)) in staged.iter().enumerate() {
            let blocked = |e| format!("{} kann nicht ersetzt werden ({e}). Läuft TeamSpeak noch?", target.display());
            let existed = match fs::symlink_metadata(target) {
                Ok(m) if m.is_file() => true,
                Ok(_) => return Err(format!("{} kann nicht ersetzt werden (keine reguläre Datei)", target.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(blocked(e)),
            };
            if existed {
                // Bei einer gescheiterten Rücknahme muss der ursprüngliche Pfad erkennbar bleiben.
                let backup = rel_to_path(&work.join(format!("{i}.old")), &installed[i].path);
                fs::create_dir_all(backup.parent().unwrap_or(&work)).map_err(blocked)?;
                fs::rename(target, &backup).map_err(blocked)?;
                undo.push((target.clone(), Some(backup)));
            }
            fs::rename(tmp, target).map_err(blocked)?;
            if !existed {
                undo.push((target.clone(), None));
            }
        }
        for ((target, _), file) in staged.iter().zip(&installed) {
            if sha256_file(target).as_deref() != Some(file.sha256.as_str()) {
                return Err(format!("Prüfsumme von {} stimmt nicht", target.display()));
            }
        }
        Ok(installed)
    })();
    let result = result.map_err(|mut message| {
        let mut rollback_failed = false;
        for (target, backup) in undo.into_iter().rev() {
            let restored = match backup {
                Some(old) => fs::rename(old, &target),
                None => fs::remove_file(&target),
            };
            if let Err(e) = restored {
                rollback_failed = true;
                message.push_str(&format!(" Rücknahme für {} fehlgeschlagen: {e}. Sicherungen in {}.", target.display(), work.display()));
            }
        }
        InstallError { message, rollback_failed }
    });
    if !matches!(&result, Err(e) if e.rollback_failed) {
        if let Err(e) = fs::remove_dir_all(&work) {
            log::error(&format!("{} konnte nicht aufgeräumt werden: {e}", work.display()));
        }
    }
    result
}

/// ETag und Last-Modified des Plugin-Pakets auf dem Server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Remote {
    pub etag: String,
    pub last_modified: String,
}

impl Remote {
    pub fn has_validators(&self) -> bool {
        !self.etag.is_empty() || !self.last_modified.is_empty()
    }
}

pub fn head(url: &str) -> Result<Remote, String> {
    let r = http::head(url)?;
    let h = |name: &str| r.header(name).unwrap_or("").trim().to_string();
    Ok(Remote { etag: h("ETag"), last_modified: h("Last-Modified") })
}

/// Hat sich das Paket seit dem gemerkten Stand geändert? None = der Server sagt es nicht (kein ETag/Last-Modified).
pub fn remote_changed(st: &PluginState, remote: &Remote) -> Option<bool> {
    remote.has_validators().then(|| remote.etag != st.etag || remote.last_modified != st.last_modified)
}

/// Ergebnis einer Plugin-Prüfung.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginStatus {
    /// Installiert und aktuell.
    #[default]
    Current,
    /// Gerade installiert oder aktualisiert.
    Installed,
    /// Ein Update liegt bereit, wurde aber nicht eingespielt.
    Outdated,
    /// Installiert, aber der Server war nicht erreichbar oder lieferte nichts Brauchbares.
    Unchecked,
    /// Nicht installiert (und konnte nicht installiert werden).
    Missing,
    /// Vor dem Dateitausch abgebrochen.
    Cancelled,
}

#[derive(Debug, Clone, Default)]
pub struct PluginReport {
    pub status: PluginStatus,
    pub warnings: Vec<String>,
    /// Erste Installation: Hinweis zur Aktivierung zeigen.
    pub first_install: bool,
    /// Das Paket wurde heruntergeladen.
    pub downloaded: bool,
    /// TeamSpeak wurde für das Update geschlossen und wieder gestartet.
    pub restarted: bool,
    /// Nach einem ungeklärten Dateitausch auch den normalen Autostart unterbinden.
    pub block_start: bool,
}

pub struct PluginJob<'a> {
    pub url: &'a str,
    pub cancel: &'a AtomicBool,
    pub plugins_dir: &'a Path,
    pub client: &'a dyn Client,
    /// Verbindungs-Link für einen Neustart nach dem Update.
    pub connect: Option<&'a str>,
    /// Ja/Nein-Frage an den Spieler.
    pub ask: &'a dyn Fn(&str) -> bool,
}

/// Prüft das Plugin und installiert oder aktualisiert es bei Bedarf. Fehler werden zu Warnungen; das Spiel soll
/// davon nie blockiert werden.
pub fn sync_plugin(job: &PluginJob, st: &mut PluginState) -> PluginReport {
    let mut rep = PluginReport::default();
    let cancelled = || job.cancel.load(Ordering::SeqCst);
    if cancelled() {
        return PluginReport { status: PluginStatus::Cancelled, ..rep };
    }
    let work = job.plugins_dir.join(UPDATE_DIR);
    if work.try_exists().unwrap_or(true) {
        rep.status = PluginStatus::Missing;
        rep.block_start = true;
        rep.warnings.push(format!("TeamSpeak-Plugin: Bitte die Sicherungen in {} prüfen. TeamSpeak wird nicht gestartet.", work.display()));
        return rep;
    }
    let installed = installed_ok(job.plugins_dir, st, true);
    let failed = |rep: &mut PluginReport, update_known: bool, msg: String| {
        log::error(&format!("TeamSpeak-Plugin: {msg}"));
        rep.status = if !installed {
            PluginStatus::Missing
        } else if update_known {
            PluginStatus::Outdated
        } else {
            PluginStatus::Unchecked
        };
        rep.warnings.push(if installed {
            format!("TeamSpeak-Plugin: {msg}; das installierte Plugin {} bleibt.", st.version)
        } else {
            format!("TeamSpeak-Plugin kann nicht installiert werden: {msg}.")
        });
    };

    let remote = match head(job.url) {
        Ok(r) => r,
        Err(e) => {
            failed(&mut rep, false, format!("Server nicht erreichbar ({e})"));
            return rep;
        }
    };
    if cancelled() {
        return PluginReport { status: PluginStatus::Cancelled, ..rep };
    }
    let changed = remote_changed(st, &remote);
    if installed && changed == Some(false) {
        log::info(&format!("TeamSpeak-Plugin {} aktuell", st.version));
        return rep;
    }
    let bytes = match http::get_bytes(job.url, PLUGIN_MAX_BYTES) {
        Ok(b) => b,
        Err(e) => {
            failed(&mut rep, changed == Some(true), format!("Download fehlgeschlagen ({e})"));
            return rep;
        }
    };
    rep.downloaded = true;
    if cancelled() {
        return PluginReport { status: PluginStatus::Cancelled, ..rep };
    }
    let package_sha = sha256_hex(&bytes);
    if installed && package_sha == st.package_sha256 {
        st.etag = remote.etag;
        st.last_modified = remote.last_modified;
        log::info(&format!("TeamSpeak-Plugin {} aktuell (Paket unverändert)", st.version));
        return rep;
    }
    let package = match read_package(&bytes) {
        Ok(p) => p,
        Err(e) => {
            failed(&mut rep, true, format!("das Paket vom Server ist ungültig ({e})"));
            return rep;
        }
    };
    let new_version = package.info.version.clone();

    // Von Hand installiert und gleich wie auf dem Server: nur merken.
    if !installed {
        match compare_package(job.plugins_dir, &package, &remote, &package_sha) {
            Ok(Some(adopted)) => {
                log::info(&format!("TeamSpeak-Plugin {new_version} war schon installiert und ist aktuell"));
                *st = adopted;
                return rep;
            }
            Ok(None) => {}
            // Nicht lesbar heißt nicht geprüft: nichts schließen, nichts ersetzen.
            Err(e) => {
                failed(&mut rep, false, e);
                return rep;
            }
        }
    }

    // Eine geladene DLL lässt sich nicht ersetzen: TeamSpeak muss dafür zu sein.
    let replaces = package.files.iter().any(|(rel, _)| rel_to_path(job.plugins_dir, rel).exists());
    if cancelled() {
        return PluginReport { status: PluginStatus::Cancelled, ..rep };
    }
    let mut closed = false;
    if replaces && job.client.is_running() {
        let outdated = |rep: &mut PluginReport, why: &str| {
            log::info(&format!("TeamSpeak-Plugin {new_version} nicht eingespielt: {why}"));
            rep.status = PluginStatus::Outdated;
            rep.warnings.push(format!("TeamSpeak-Plugin veraltet ({}; neu: {new_version}): {why}", if st.version.is_empty() { "unbekannt" } else { &st.version }));
        };
        let agreed = (job.ask)(CLOSE_QUESTION);
        if cancelled() {
            return PluginReport { status: PluginStatus::Cancelled, ..rep };
        }
        if !agreed {
            outdated(&mut rep, "TeamSpeak läuft, das Update wird beim nächsten Start eingespielt.");
            return rep;
        }
        log::info("TeamSpeak wird für das Plugin-Update geschlossen");
        if !job.client.close(CLOSE_TIMEOUT) {
            outdated(&mut rep, "TeamSpeak hat sich nicht schließen lassen.");
            return rep;
        }
        closed = true;
    }

    match install_checked(job.plugins_dir, &package.files, job.cancel) {
        Ok(files) => {
            rep.status = PluginStatus::Installed;
            rep.first_install = !st.hint_shown;
            log::info(&format!(
                "TeamSpeak-Plugin {new_version} installiert nach {} (vorher {})",
                job.plugins_dir.display(),
                if st.version.is_empty() { "keins" } else { &st.version }
            ));
            *st = PluginState {
                version: new_version,
                etag: remote.etag,
                last_modified: remote.last_modified,
                package_sha256: package_sha,
                plugins_dir: job.plugins_dir.to_string_lossy().into_owned(),
                files,
                hint_shown: true,
            };
        }
        Err(e) if !e.rollback_failed && cancelled() => return PluginReport { status: PluginStatus::Cancelled, ..rep },
        Err(e) if !e.rollback_failed && installed && installed_ok(job.plugins_dir, st, true) => failed(&mut rep, true, e.message),
        Err(e) => {
            rep.block_start = true;
            rep.status = PluginStatus::Missing;
            let msg = format!("TeamSpeak-Plugin: {}. Kein geprüfter Stand, TeamSpeak wird nicht gestartet.", e.message);
            log::error(&msg);
            rep.warnings.push(msg);
        }
    }

    if closed && !rep.block_start && !cancelled() {
        match job.client.start(job.connect) {
            Ok(()) => {
                rep.restarted = true;
                log::info("TeamSpeak nach dem Plugin-Update wieder gestartet");
            }
            Err(e) => {
                log::error(&format!("TeamSpeak-Neustart: {e}"));
                rep.warnings.push(format!("TeamSpeak konnte nach dem Update nicht wieder gestartet werden ({e})."));
            }
        }
    }
    rep
}

/// Vergleicht Versionen wie 8.0.26 zahlenweise: ist v mindestens min?
pub fn version_at_least(v: &str, min: &str) -> bool {
    let parts = |s: &str| s.split(['.', '-', ' ']).map(|p| p.trim().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (a, b) = (parts(v), parts(min));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    true
}

// ---------------------------------------------------------------------------------------------------------------
// Installer
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallerSpec {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

impl InstallerSpec {
    /// Nur mit Adresse, Größe und Prüfsumme wird ein Installer angeboten.
    pub fn is_available(&self) -> bool {
        self.url.trim().starts_with("https://") && self.size > 0 && self.sha256.trim().len() == 64
    }
}

/// Dateiname aus der Adresse (nur sichere Zeichen), sonst ein fester Name.
pub fn installer_file_name(url: &str) -> String {
    let last = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
    let ok = !last.is_empty()
        && last.len() <= 100
        && last.to_ascii_lowercase().ends_with(".exe")
        && !last.starts_with('.')
        && last.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok { last.to_string() } else { "TeamSpeak3-Installer.exe".to_string() }
}

/// Passt die Datei zu Größe und Prüfsumme?
pub fn file_matches(path: &Path, size: u64, sha256: &str) -> bool {
    fs::metadata(path).map(|m| m.is_file() && m.len() == size).unwrap_or(false)
        && sha256_file(path).is_some_and(|h| h.eq_ignore_ascii_case(sha256.trim()))
}

/// Schreibt den Inhalt nach dest (über dest.part), prüft dabei Größe und SHA-256. Bei Abweichung oder Abbruch bleibt
/// nichts liegen.
pub fn save_verified(
    reader: &mut dyn Read,
    dest: &Path,
    size: u64,
    sha256: &str,
    cancel: &AtomicBool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", parent.display()))?;
    }
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let result = (|| -> Result<(), String> {
        let mut f = fs::File::create(&part).map_err(|e| format!("{} kann nicht geschrieben werden: {e}", part.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("Abgebrochen.".into());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("Download abgebrochen: {e}"))?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > size {
                return Err("Die Datei ist größer als erwartet und wurde verworfen.".into());
            }
            hasher.update(&buf[..n]);
            f.write_all(&buf[..n]).map_err(|e| format!("{} kann nicht geschrieben werden: {e}", part.display()))?;
            on_bytes(done);
        }
        if done != size {
            return Err(format!("Die Datei ist unvollständig ({done} von {size} Bytes) und wurde verworfen."));
        }
        if !hex(&hasher.finalize()).eq_ignore_ascii_case(sha256.trim()) {
            return Err("Die Prüfsumme (SHA-256) stimmt nicht; die Datei wurde verworfen und nicht gestartet.".into());
        }
        f.sync_all().ok();
        Ok(())
    })();
    match result {
        Ok(()) => fs::rename(&part, dest).map_err(|e| {
            let _ = fs::remove_file(&part);
            format!("{} kann nicht angelegt werden: {e}", dest.display())
        }),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

/// Lädt den Installer nach downloads_dir und prüft Größe und SHA-256. Eine schon passende Datei wird weiter benutzt.
pub fn download_installer(
    spec: &InstallerSpec,
    downloads_dir: &Path,
    cancel: &AtomicBool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<PathBuf, String> {
    if !spec.is_available() {
        return Err("Für den TeamSpeak-Installer ist keine Adresse mit Prüfsumme hinterlegt.".into());
    }
    let dest = downloads_dir.join(installer_file_name(&spec.url));
    if file_matches(&dest, spec.size, &spec.sha256) {
        log::info(&format!("TeamSpeak-Installer schon vorhanden: {}", dest.display()));
        on_bytes(spec.size);
        return Ok(dest);
    }
    let _ = fs::remove_file(&dest);
    log::info(&format!("TeamSpeak-Installer wird geladen: {}", spec.url));
    let resp = http::get(spec.url.trim()).map_err(|e| format!("TeamSpeak-Installer kann nicht geladen werden: {e}"))?;
    if let Some(len) = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok()) {
        if len != spec.size {
            return Err(format!(
                "Der TeamSpeak-Installer auf dem Server hat eine andere Größe als erwartet ({len} statt {} Bytes); er wird nicht geladen.",
                spec.size
            ));
        }
    }
    let mut reader = resp.into_reader();
    save_verified(&mut reader, &dest, spec.size, &spec.sha256, cancel, on_bytes)?;
    log::info(&format!("TeamSpeak-Installer geprüft (SHA-256 stimmt): {}", dest.display()));
    Ok(dest)
}

/// Startet den Installer sichtbar; der Spieler klickt selbst durch. Verlangt er Adminrechte, über den Explorer
/// (dann erscheint die Windows-Abfrage).
pub fn run_installer(path: &Path) -> Result<(), String> {
    match Command::new(path).current_dir(path.parent().unwrap_or(Path::new("."))).spawn() {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(740) => Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Der Installer kann nicht gestartet werden: {e}")),
        Err(e) => Err(format!("Der Installer kann nicht gestartet werden: {e}")),
    }
}

#[cfg(test)]
mod tests;
