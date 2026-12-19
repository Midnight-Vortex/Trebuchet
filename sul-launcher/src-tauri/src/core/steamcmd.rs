//! C: Mods über steamcmd (Valve) laden.
use crate::core::download::{BatchResult, DlEvent, ModDownloader, Request};
use crate::core::{fsutil, http, log, mods, procs};
use std::cell::RefCell;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::OnceLock;
use std::time::Duration;

pub const STEAMCMD_URL: &str = "https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip";
pub const STEAMCMD_EXE: &str = "steamcmd.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmdEvent {
    Downloading(String),
    Success(String),
    Failed(String, String),
}

#[derive(Debug, Default)]
pub struct RunResult {
    pub succeeded: HashSet<String>,
    pub failed: HashMap<String, String>,
    pub exit_code: Option<i32>,
}

/// Argumente: +force_install_dir <mods> +login anonymous +workshop_download_item 440900 <id> ... +quit
pub fn build_args(install_dir: &Path, ids: &[String]) -> Vec<String> {
    let mut args = vec![
        "+force_install_dir".to_string(),
        install_dir.to_string_lossy().into_owned(),
        "+login".to_string(),
        "anonymous".to_string(),
    ];
    for id in ids {
        args.push("+workshop_download_item".to_string());
        args.push("440900".to_string());
        args.push(id.clone());
    }
    args.push("+quit".to_string());
    args
}

fn regexes() -> &'static [Regex; 3] {
    static RE: OnceLock<[Regex; 3]> = OnceLock::new();
    RE.get_or_init(|| {
        [
            Regex::new(r"Success\. Downloaded item (\d+)").unwrap(),
            Regex::new(r"ERROR! Download item (\d+) failed \(([^)]*)\)").unwrap(),
            Regex::new(r"Downloading item (\d+)").unwrap(),
        ]
    })
}

/// Eine Ausgabezeile von steamcmd auswerten.
pub fn parse_line(line: &str) -> Option<CmdEvent> {
    let [ok, err, dl] = regexes();
    if let Some(c) = ok.captures(line) {
        return Some(CmdEvent::Success(c[1].to_string()));
    }
    if let Some(c) = err.captures(line) {
        return Some(CmdEvent::Failed(c[1].to_string(), c[2].to_string()));
    }
    dl.captures(line).map(|c| CmdEvent::Downloading(c[1].to_string()))
}

/// Eine Zeile aus steamcmds eigenem Protokoll logs\workshop_log.txt auswerten.
/// steamcmd gibt seine Konsolenausgabe über eine Pipe oft gar nicht oder erst am Ende weiter (vor allem nach dem
/// Selbst-Update beim ersten Start); das Protokoll schreibt es dagegen sofort.
pub fn parse_log_line(line: &str) -> Option<CmdEvent> {
    static RE: OnceLock<[Regex; 2]> = OnceLock::new();
    let [result, requested] = RE.get_or_init(|| {
        [
            Regex::new(r"Download item (\d+) result : (.+?)\s*$").unwrap(),
            Regex::new(r"Download item (\d+) requested by app").unwrap(),
        ]
    });
    if let Some(c) = result.captures(line) {
        return Some(if &c[2] == "OK" {
            CmdEvent::Success(c[1].to_string())
        } else {
            CmdEvent::Failed(c[1].to_string(), c[2].to_string())
        });
    }
    requested.captures(line).map(|c| CmdEvent::Downloading(c[1].to_string()))
}

/// Liest fortlaufend die neuen Zeilen einer Protokolldatei, die ein anderes Programm schreibt.
pub struct LogTail {
    path: PathBuf,
    offset: u64,
    rest: Vec<u8>,
}

impl LogTail {
    /// Beginnt am jetzigen Ende der Datei (ältere Läufe zählen nicht).
    pub fn at_end(path: PathBuf) -> Self {
        let offset = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        LogTail { path, offset, rest: Vec::new() }
    }

    pub fn poll(&mut self) -> Vec<String> {
        use std::io::{Seek, SeekFrom};
        let Ok(mut file) = fs::File::open(&self.path) else { return Vec::new() };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // Datei wurde neu angelegt oder gekürzt.
            self.offset = 0;
            self.rest.clear();
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return Vec::new();
        }
        let mut buf = Vec::new();
        let Ok(n) = file.take(len - self.offset).read_to_end(&mut buf) else { return Vec::new() };
        self.offset += n as u64;
        self.rest.extend_from_slice(&buf);
        let mut lines = Vec::new();
        while let Some(pos) = self.rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() {
                lines.push(text);
            }
        }
        lines
    }
}

fn apply_event(result: &mut RunResult, ev: &CmdEvent) {
    match ev {
        CmdEvent::Success(id) => {
            result.failed.remove(id);
            result.succeeded.insert(id.clone());
        }
        CmdEvent::Failed(id, why) => {
            if !result.succeeded.contains(id) {
                result.failed.insert(id.clone(), why.clone());
            }
        }
        CmdEvent::Downloading(_) => {}
    }
}

/// Entpackt ein Zip sicher (nur Pfade innerhalb des Zielordners).
pub fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("Zip kann nicht geöffnet werden: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Zip ist beschädigt: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Zip ist beschädigt: {e}"))?;
        let Some(name) = entry.enclosed_name() else { continue };
        let out = dest.join(name);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut target = fs::File::create(&out).map_err(|e| format!("{} kann nicht geschrieben werden: {e}", out.display()))?;
        let written = std::io::copy(&mut entry, &mut target).map_err(|e| format!("Entpacken fehlgeschlagen: {e}"))?;
        if written != entry.size() {
            return Err(format!("{} wurde unvollständig entpackt.", out.display()));
        }
        target.sync_all().map_err(|e| format!("{} kann nicht gespeichert werden: {e}", out.display()))?;
    }
    Ok(())
}

fn nonempty_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Sorgt dafür, dass steamcmd.exe im Ordner liegt (lädt und entpackt es beim ersten Bedarf).
pub fn ensure_steamcmd(dir: &Path) -> Result<PathBuf, String> {
    let exe = dir.join(STEAMCMD_EXE);
    if nonempty_file(&exe) {
        return Ok(exe);
    }
    fs::create_dir_all(dir).map_err(|e| format!("Ordner {} kann nicht angelegt werden: {e}", dir.display()))?;
    log::info("steamcmd wird heruntergeladen");
    let resp = http::agent().get(STEAMCMD_URL).call().map_err(|e| format!("steamcmd kann nicht geladen werden: {e}"))?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("steamcmd kann nicht geladen werden: {e}"))?;
    install_steamcmd(dir, &bytes)
}

fn install_steamcmd(dir: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    // Auf demselben Laufwerk entpacken. Erst nach dem letzten Eintrag die Startdatei freigeben.
    let tmp = tempfile::tempdir_in(dir).map_err(|e| format!("Temporärer Ordner für steamcmd kann nicht angelegt werden: {e}"))?;
    let zip_path = tmp.path().join("steamcmd.zip");
    fs::write(&zip_path, bytes).map_err(|e| format!("steamcmd.zip kann nicht gespeichert werden: {e}"))?;
    let unpacked = tmp.path().join("entpackt");
    extract_zip(&zip_path, &unpacked)?;
    let staged = unpacked.join(STEAMCMD_EXE);
    if !nonempty_file(&staged) {
        return Err("steamcmd.exe fehlt nach dem Entpacken oder ist leer.".into());
    }
    let exe = dir.join(STEAMCMD_EXE);
    fs::rename(staged, &exe).map_err(|e| format!("steamcmd.exe kann nicht installiert werden: {e}"))?;
    Ok(exe)
}

/// Startet steamcmd fensterlos und wertet die Ausgabe aus. Bei cancel wird steamcmd beendet.
pub fn run(
    exe: &Path,
    install_dir: &Path,
    ids: &[String],
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&CmdEvent),
    on_tick: &mut dyn FnMut(),
) -> Result<RunResult, String> {
    fs::create_dir_all(install_dir).map_err(|e| e.to_string())?;
    let mut tail = LogTail::at_end(exe.parent().unwrap_or(install_dir).join("logs").join("workshop_log.txt"));
    let mut cmd = Command::new(exe);
    cmd.args(build_args(install_dir, ids))
        .current_dir(exe.parent().unwrap_or(install_dir))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    procs::no_window(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("steamcmd kann nicht gestartet werden: {e}"))?;
    let stdout = child.stdout.take().ok_or("Keine Ausgabe von steamcmd.")?;
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    for part in String::from_utf8_lossy(&buf).split('\r') {
                        let line = part.trim();
                        if !line.is_empty() && tx.send(line.to_string()).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });

    let mut result = RunResult::default();
    loop {
        if cancel.load(Ordering::SeqCst) {
            // steamcmd startet sich nach einem Selbst-Update als Kindprozess neu: den ganzen Prozessbaum beenden.
            // Der Lesefaden wird nicht abgewartet; er endet, sobald der letzte Prozess die Pipe schließt.
            let mut kill = Command::new("taskkill");
            kill.args(["/PID", &child.id().to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null());
            procs::no_window(&mut kill);
            let _ = kill.status();
            let _ = child.kill();
            let _ = child.wait();
            return Err("Abgebrochen.".into());
        }
        for line in tail.poll() {
            if let Some(ev) = parse_log_line(&line) {
                log::info(&format!("steamcmd-Protokoll: {line}"));
                apply_event(&mut result, &ev);
                on_event(&ev);
            }
        }
        match rx.recv_timeout(Duration::from_millis(400)) {
            Ok(line) => {
                log::info(&format!("steamcmd: {line}"));
                if let Some(ev) = parse_line(&line) {
                    apply_event(&mut result, &ev);
                    on_event(&ev);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => on_tick(),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = reader.join();
    let status = child.wait().map_err(|e| e.to_string())?;
    for line in tail.poll() {
        if let Some(ev) = parse_log_line(&line) {
            apply_event(&mut result, &ev);
            on_event(&ev);
        }
    }
    result.exit_code = status.code();
    Ok(result)
}

/// Ausweichweg: Mods über steamcmd laden (eine Anmeldung je Aufruf, Fortschritt aus workshop_log.txt).
pub struct Steamcmd {
    pub exe: PathBuf,
}

impl ModDownloader for Steamcmd {
    fn name(&self) -> &'static str {
        "steamcmd"
    }

    fn download(&self, req: &Request, on_event: &mut dyn FnMut(&DlEvent)) -> BatchResult {
        let content = mods::content_dir(req.mods_root);
        let downloads = mods::downloads_dir(req.mods_root);
        let on_event = RefCell::new(on_event);
        let current = RefCell::new(String::new());
        let finished: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
        let finish = |id: &str| {
            if finished.borrow_mut().insert(id.to_string()) {
                (on_event.borrow_mut())(&DlEvent::Finished { id: id.to_string(), manifest_id: 0, fetched: 0 });
            }
        };
        let mut on_cmd = |ev: &CmdEvent| match ev {
            CmdEvent::Downloading(id) => {
                *current.borrow_mut() = id.clone();
                (on_event.borrow_mut())(&DlEvent::Started(id.clone()));
            }
            CmdEvent::Success(id) => {
                finish(id);
                current.borrow_mut().clear();
            }
            CmdEvent::Failed(..) => {}
        };
        let mut on_tick = || {
            let id = current.borrow().clone();
            if !id.is_empty() {
                let total = req.size_of(&id);
                let done = fsutil::dir_size(&downloads.join(&id)).min(total);
                (on_event.borrow_mut())(&DlEvent::Bytes { id, done, total });
            }
        };
        let ok = |id: &String, r: &RunResult, saw: bool| {
            mods::resolve_mod_file(&content.join(id)).is_some() && (r.succeeded.contains(id) || (!saw && r.exit_code == Some(0)))
        };
        let mut reasons: HashMap<String, String> = HashMap::new();
        // Bei Abbruch oder Startfehler gelten nur die Mods, für die steamcmd schon Erfolg gemeldet hat.
        let partial = |e: String, finished: &HashSet<String>| BatchResult {
            succeeded: req.ids.iter().filter(|id| finished.contains(*id)).map(|id| (id.clone(), 0)).collect(),
            failed: Vec::new(),
            aborted: Some(e),
        };

        let first = match run(&self.exe, req.mods_root, req.ids, req.cancel, &mut on_cmd, &mut on_tick) {
            Ok(r) => r,
            Err(e) => return partial(e, &finished.borrow()),
        };
        let saw_output = !first.succeeded.is_empty() || !first.failed.is_empty();
        reasons.extend(first.failed.clone());
        let failed: Vec<String> = req.ids.iter().filter(|id| !ok(id, &first, saw_output)).cloned().collect();

        // steamcmd bricht bei großen Mods gern mit Timeout ab und setzt beim zweiten Aufruf fort: einmal einzeln wiederholen.
        let mut still_failed = Vec::new();
        for id in failed {
            log::info(&format!("Mod {id} wird erneut geladen"));
            *current.borrow_mut() = id.clone();
            (on_event.borrow_mut())(&DlEvent::Started(id.clone()));
            let r = match run(&self.exe, req.mods_root, std::slice::from_ref(&id), req.cancel, &mut on_cmd, &mut on_tick) {
                Ok(r) => r,
                Err(e) => return partial(e, &finished.borrow()),
            };
            reasons.extend(r.failed.clone());
            let saw = !r.succeeded.is_empty() || !r.failed.is_empty();
            if ok(&id, &r, saw) {
                finish(&id);
            } else {
                still_failed.push(id);
            }
        }

        let failed_set: HashSet<&String> = still_failed.iter().collect();
        BatchResult {
            succeeded: req.ids.iter().filter(|id| !failed_set.contains(id)).map(|id| (id.clone(), 0)).collect(),
            failed: still_failed
                .iter()
                .map(|id| (id.clone(), reasons.get(id).cloned().unwrap_or_else(|| "steamcmd meldete keinen Erfolg".into())))
                .collect(),
            aborted: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn builds_arguments_in_order() {
        let args = build_args(Path::new(r"C:\Daten\mods"), &["1".to_string(), "2".to_string()]);
        assert_eq!(
            args,
            vec![
                "+force_install_dir", r"C:\Daten\mods", "+login", "anonymous",
                "+workshop_download_item", "440900", "1",
                "+workshop_download_item", "440900", "2", "+quit"
            ]
        );
    }

    #[test]
    fn parses_output_lines() {
        assert_eq!(
            parse_line(r#"Success. Downloaded item 880454836 to "C:\x\steamapps\workshop\content\440900\880454836" (1234 bytes) "#),
            Some(CmdEvent::Success("880454836".into()))
        );
        assert_eq!(
            parse_line("ERROR! Download item 3326046488 failed (Timeout)."),
            Some(CmdEvent::Failed("3326046488".into(), "Timeout".into()))
        );
        assert_eq!(parse_line("Downloading item 42 ..."), Some(CmdEvent::Downloading("42".into())));
        assert_eq!(parse_line("Loading Steam API...OK"), None);
    }

    #[test]
    fn reads_the_workshop_log_of_steamcmd() {
        assert_eq!(
            parse_log_line("[2026-11-30 14:37:06] [AppID 440900] Download item 3781433448 result : OK"),
            Some(CmdEvent::Success("3781433448".into()))
        );
        assert_eq!(
            parse_log_line("[2026-11-30 14:37:06] [AppID 440900] Download item 5 result : Timeout\r"),
            Some(CmdEvent::Failed("5".into(), "Timeout".into()))
        );
        assert_eq!(
            parse_log_line("[2026-11-30 14:37:06] [AppID 440900] Download item 3775039607 requested by app"),
            Some(CmdEvent::Downloading("3775039607".into()))
        );
        assert_eq!(parse_log_line("[2026-11-30 14:37:06] [AppID 440900] Finished Workshop download job : No Error"), None);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workshop_log.txt");
        fs::write(&path, "alt: Download item 1 result : OK\r\n").unwrap();
        let mut tail = LogTail::at_end(path.clone());
        assert!(tail.poll().is_empty());
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"Download item 2 requested by app\r\nDownload item 2 res").unwrap();
        assert_eq!(tail.poll(), vec!["Download item 2 requested by app"]);
        f.write_all(b"ult : OK\r\n").unwrap();
        assert_eq!(tail.poll(), vec!["Download item 2 result : OK"]);
        fs::write(&path, "neu\n").unwrap();
        assert_eq!(tail.poll(), vec!["neu"]);

        let mut r = RunResult::default();
        apply_event(&mut r, &CmdEvent::Failed("2".into(), "Timeout".into()));
        apply_event(&mut r, &CmdEvent::Success("2".into()));
        apply_event(&mut r, &CmdEvent::Failed("2".into(), "spät".into()));
        assert!(r.succeeded.contains("2") && r.failed.is_empty());
    }

    #[test]
    fn failed_extraction_does_not_publish_steamcmd() {
        let dir = tempfile::tempdir().unwrap();
        let archive = |data: &[u8], fail: bool| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            w.start_file(STEAMCMD_EXE, opt).unwrap();
            w.write_all(data).unwrap();
            if fail {
                // Die EXE ist schon entpackt, aber kein Ordner für den zweiten Eintrag.
                w.start_file("steamcmd.exe/fehler", opt).unwrap();
                w.write_all(b"x").unwrap();
            }
            w.finish().unwrap().into_inner()
        };
        assert!(install_steamcmd(dir.path(), &archive(b"exe", true)).is_err());
        assert!(install_steamcmd(dir.path(), &archive(b"", false)).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let exe = install_steamcmd(dir.path(), &archive(b"exe", false)).unwrap();
        assert_eq!(fs::read(exe).unwrap(), b"exe");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn extracts_zip_safely() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("t.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            w.start_file("steamcmd.exe", opt).unwrap();
            w.write_all(b"exe").unwrap();
            w.start_file("sub/a.txt", opt).unwrap();
            w.write_all(b"a").unwrap();
            w.start_file("../boese.txt", opt).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let dest = dir.path().join("out");
        extract_zip(&zip_path, &dest).unwrap();
        assert_eq!(fs::read(dest.join("steamcmd.exe")).unwrap(), b"exe");
        assert_eq!(fs::read(dest.join("sub").join("a.txt")).unwrap(), b"a");
        assert!(!dir.path().join("boese.txt").exists());
        assert_eq!(ensure_steamcmd(&dest).unwrap(), dest.join("steamcmd.exe"));
    }
}
