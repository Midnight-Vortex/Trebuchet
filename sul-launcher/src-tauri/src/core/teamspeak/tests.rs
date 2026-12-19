use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

// ---------- Hilfen ----------

/// Plugin-Paket wie auf dem Server: package.ini und plugins/<dll>.
fn package(version: &str, platforms: &str, dll: &[u8]) -> Vec<u8> {
    package_with(version, platforms, &[("plugins/conan_exiles.dll", dll)])
}

fn package_with(version: &str, platforms: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut buf = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opt = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file("package.ini", opt).unwrap();
        write!(z, "Name = Conan Exiles\r\nType = Plugin\r\nAuthor = Dino_Rex (TeamSpeak port)\r\nVersion = {version}\r\nPlatforms = {platforms}\r\nDescription = \"Proximity voice for Conan Exiles.\"\r\n").unwrap();
        for (name, data) in files {
            z.start_file(*name, opt).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

/// Kleiner HTTP-Server für Tests: liefert body mit ETag, zählt GET-Anfragen.
struct TestServer {
    url: String,
    content: Arc<Mutex<(Vec<u8>, String)>>,
    gets: Arc<AtomicUsize>,
}

fn serve(body: Vec<u8>, etag: &str) -> TestServer {
    serve_with_cancel(body, etag, None)
}

fn serve_with_cancel(body: Vec<u8>, etag: &str, cancel: Option<Arc<AtomicBool>>) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/ts3/conan_exiles-win64.ts3_plugin", listener.local_addr().unwrap());
    let content = Arc::new(Mutex::new((body, etag.to_string())));
    let gets = Arc::new(AtomicUsize::new(0));
    let (c, g) = (content.clone(), gets.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            if reader.read_line(&mut first).is_err() {
                continue;
            }
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let (body, etag) = c.lock().unwrap().clone();
            let is_get = first.starts_with("GET");
            if is_get {
                g.fetch_add(1, Ordering::SeqCst);
                if let Some(flag) = &cancel {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            let etag_line = if etag.is_empty() { String::new() } else { format!("ETag: \"{etag}\"\r\n") };
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{etag_line}Connection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes());
            if is_get {
                let _ = stream.write_all(&body);
            }
        }
    });
    TestServer { url, content, gets }
}

/// Nachgebildetes TeamSpeak.
#[derive(Default)]
struct FakeClient {
    running: Mutex<bool>,
    closes: bool,
    close_calls: AtomicUsize,
    starts: Mutex<Vec<Option<String>>>,
}

impl Client for FakeClient {
    fn is_running(&self) -> bool {
        *self.running.lock().unwrap()
    }
    fn close(&self, _timeout: Duration) -> bool {
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        if self.closes {
            *self.running.lock().unwrap() = false;
        }
        self.closes
    }
    fn start(&self, connect: Option<&str>) -> Result<(), String> {
        self.starts.lock().unwrap().push(connect.map(String::from));
        *self.running.lock().unwrap() = true;
        Ok(())
    }
}

fn run(url: &str, dir: &Path, client: &FakeClient, answer: bool, st: &mut PluginState) -> (PluginReport, usize) {
    let asked = AtomicUsize::new(0);
    let ask = |q: &str| {
        assert_eq!(q, CLOSE_QUESTION);
        asked.fetch_add(1, Ordering::SeqCst);
        answer
    };
    let cancel = AtomicBool::new(false);
    let job = PluginJob { url, plugins_dir: dir, client, connect: Some("ts3server://schattenundlicht"), ask: &ask, cancel: &cancel };
    let rep = sync_plugin(&job, st);
    (rep, asked.load(Ordering::SeqCst))
}

// ---------- Erkennen ----------

#[test]
fn finds_install_dir_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join(CLIENT_EXE), b"x").unwrap();
    let cands: Vec<Candidate> = vec![(a.clone(), Some("1".into())), (b.clone(), None), (b.clone(), Some("1".into()))];
    let (dir, loc) = pick_install("", &cands).unwrap();
    assert_eq!(dir, b);
    assert_eq!(loc.as_deref(), Some("1"), "ConfigLocation vom Registry-Eintrag desselben Ordners");

    // Einstellung geht vor, muss aber gültig sein.
    assert!(pick_install(&a.to_string_lossy(), &cands).unwrap_err().contains("nicht gefunden"));
    fs::write(a.join(CLIENT_EXE), b"x").unwrap();
    assert_eq!(pick_install(&format!("\"{}\"", a.display()), &[]).unwrap(), (a.clone(), None));
    assert_eq!(pick_install("", &[(tmp.path().join("fehlt"), None)]).unwrap_err(), "TeamSpeak 3 ist nicht installiert.");
}

#[test]
fn reads_protocol_command() {
    assert_eq!(
        exe_from_command(r#""C:\Program Files\TeamSpeak 3 Client\ts3client_win64.exe" -- "%1""#),
        Some(PathBuf::from(r"C:\Program Files\TeamSpeak 3 Client\ts3client_win64.exe"))
    );
    assert_eq!(exe_from_command(r"C:\TS\ts3client_win64.EXE %1"), Some(PathBuf::from(r"C:\TS\ts3client_win64.EXE")));
    assert_eq!(exe_from_command(""), None);
    assert_eq!(exe_from_command("irgendwas"), None);
}

#[test]
fn config_dir_follows_config_location() {
    let tmp = tempfile::tempdir().unwrap();
    let inst = tmp.path().join("TS");
    let appdata = tmp.path().join("AppData");
    assert_eq!(config_dir_for(&inst, Some("1"), Some(&appdata)), inst.join("config"));
    assert_eq!(config_dir_for(&inst, Some("0"), Some(&appdata)), appdata.join("TS3Client"));
    assert_eq!(config_dir_for(&inst, None, Some(&appdata)), appdata.join("TS3Client"));
    // Ohne Registry-Wert, nur portable Einstellungen vorhanden.
    fs::create_dir_all(inst.join("config")).unwrap();
    fs::write(inst.join("config").join("settings.db"), b"").unwrap();
    assert_eq!(config_dir_for(&inst, None, Some(&appdata)), inst.join("config"));
    fs::create_dir_all(appdata.join("TS3Client")).unwrap();
    assert_eq!(config_dir_for(&inst, None, Some(&appdata)), appdata.join("TS3Client"));
    let i = Install { dir: inst.clone(), config_dir: appdata.join("TS3Client") };
    assert_eq!(i.exe(), inst.join(CLIENT_EXE));
    assert_eq!(i.plugins_dir(), appdata.join("TS3Client").join("plugins"));
}

#[test]
fn detection_on_this_pc_does_not_fail_hard() {
    // TeamSpeak ist auf dem Entwicklungsrechner nicht installiert; die Erkennung darf trotzdem nicht abstürzen.
    match detect("") {
        Ok(i) => assert!(i.exe().is_file()),
        Err(e) => assert_eq!(e, "TeamSpeak 3 ist nicht installiert."),
    }
    assert!(detect(r"C:\gibt\es\nicht").unwrap_err().contains("nicht gefunden"));
}

#[test]
fn connect_link_is_checked() {
    assert_eq!(connect_url("schattenundlicht", "").as_deref(), Some("ts3server://schattenundlicht?port=9987"));
    assert_eq!(
        connect_url("schattenundlicht", " Conan der Große ").as_deref(),
        Some("ts3server://schattenundlicht?port=9987&nickname=Conan%20der%20Gro%C3%9Fe")
    );
    // Nichts aus dem Namen kann den Link oder die Kommandozeile verändern.
    assert_eq!(
        connect_url("schattenundlicht", "a\" &password=1").as_deref(),
        Some("ts3server://schattenundlicht?port=9987&nickname=a%22%20%26password%3D1")
    );
    assert_eq!(connect_url(" ts.example.org:9988 ", "").as_deref(), Some("ts3server://ts.example.org:9988"));
    assert_eq!(connect_url("ts.example.org:9988", "Abc").as_deref(), Some("ts3server://ts.example.org:9988?nickname=Abc"));
    assert_eq!(connect_url("", "Abc"), None);
    assert_eq!(connect_url("a b", ""), None);
    assert_eq!(connect_url("x?password=1", ""), None);
    assert_eq!(connect_url("x\" --evil", ""), None);
}

// ---------- Paket ----------

#[test]
fn parses_package_ini() {
    let i = parse_package_ini("\u{feff}Name = Conan Exiles\r\nVersion = 8.0.26\r\nPlatforms = win64\r\nDescription = \"a = b\"\r\n");
    assert_eq!(i.name, "Conan Exiles");
    assert_eq!(i.version, "8.0.26");
    assert_eq!(i.platforms, vec!["win64"]);
    assert_eq!(parse_package_ini("platforms = win32, WIN64").platforms, vec!["win32", "win64"]);
}

#[test]
fn checks_package_content() {
    let p = read_package(&package("8.0.26", "win64", b"DLL")).unwrap();
    assert_eq!(p.info.version, "8.0.26");
    assert_eq!(p.files, vec![("conan_exiles.dll".to_string(), b"DLL".to_vec())]);

    assert!(read_package(&package("8.0.26", "win32", b"DLL")).unwrap_err().contains("win64"));
    assert!(read_package(&package("", "win64", b"DLL")).unwrap_err().contains("Version"));
    assert!(read_package(b"kein zip").is_err());
    let no_dll = package_with("1", "win64", &[("plugins/readme.txt", b"x")]);
    assert!(read_package(&no_dll).unwrap_err().contains("DLL"));
    // Andere Einträge werden ignoriert, Unterordner unter plugins/ sind erlaubt.
    let extra = package_with("1", "win64", &[("plugins/a.dll", b"a"), ("plugins/a/res.png", b"p"), ("andere.txt", b"o")]);
    let p = read_package(&extra).unwrap();
    let names: Vec<&str> = p.files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["a.dll", "a/res.png"]);
}

#[test]
fn rejects_paths_outside_the_plugin_folder() {
    assert_eq!(plugin_rel_path("plugins/x.dll").as_deref(), Some("x.dll"));
    assert_eq!(plugin_rel_path(r"plugins\sub\x.dll").as_deref(), Some("sub/x.dll"));
    assert_eq!(plugin_rel_path("plugins/../x.dll"), None);
    assert_eq!(plugin_rel_path("plugins/C:/x.dll"), None);
    assert_eq!(plugin_rel_path("plugins//x.dll"), None);
    assert_eq!(plugin_rel_path("plugins/"), None);
    assert_eq!(plugin_rel_path("andere/x.dll"), None);
    let evil = package_with("1", "win64", &[("plugins/a.dll", b"a"), ("plugins/../../böse.dll", b"b")]);
    assert!(read_package(&evil).unwrap_err().contains("unzulässiger Pfad"));
}

#[test]
fn installs_files_via_side_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let files = vec![("conan_exiles.dll".to_string(), b"neu".to_vec()), ("sub/r.txt".to_string(), b"r".to_vec())];
    let inst = install_files(&dir, &files).unwrap();
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"neu");
    assert_eq!(fs::read(dir.join("sub").join("r.txt")).unwrap(), b"r");
    assert_eq!(inst[0].size, 3);
    assert_eq!(inst[0].sha256, sha256_hex(b"neu"));
    let leftovers: Vec<_> = fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(NEW_SUFFIX)).collect();
    assert!(leftovers.is_empty());

    // Erst das zweite Ziel ist blockiert. Die erste Datei muss zurück oder bei Erstinstallation wieder weg.
    let blocked = tmp.path().join("p2");
    fs::create_dir_all(blocked.join("sub/r.txt")).unwrap();
    let dll = blocked.join(PLUGIN_FILE);
    assert!(install_files(&blocked, &files).is_err());
    assert!(!dll.exists());
    fs::write(&dll, b"alt").unwrap();
    let err = install_files(&blocked, &files).unwrap_err();
    assert!(err.contains("r.txt") && err.contains("kann nicht ersetzt werden"), "{err}");
    assert_eq!(fs::read(&dll).unwrap(), b"alt");
    assert!(blocked.join("sub/r.txt").is_dir());
    assert!(!blocked.join(UPDATE_DIR).exists());
}

#[test]
fn cancel_after_staging_preserves_old_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dll = tmp.path().join(PLUGIN_FILE);
    fs::write(&dll, b"alt").unwrap();
    let files = [(PLUGIN_FILE.to_string(), b"neu".to_vec())];
    let err = install_checked(tmp.path(), &files, &AtomicBool::new(true)).unwrap_err();
    assert_eq!(err.message, "Abgebrochen.");
    assert_eq!(fs::read(dll).unwrap(), b"alt");
    assert!(!tmp.path().join(UPDATE_DIR).exists());
}

#[test]
fn installed_check_uses_size_and_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let files = install_files(&dir, &[("a.dll".to_string(), b"abc".to_vec())]).unwrap();
    let st = PluginState { version: "1".into(), plugins_dir: dir.to_string_lossy().into(), files, ..Default::default() };
    assert!(installed_ok(&dir, &st, true));
    assert!(!installed_ok(&tmp.path().join("anders"), &st, true), "anderer Plugin-Ordner");
    fs::write(dir.join("a.dll"), b"abd").unwrap();
    assert!(installed_ok(&dir, &st, false), "gleiche Größe");
    assert!(!installed_ok(&dir, &st, true), "andere Prüfsumme");
    fs::remove_file(dir.join("a.dll")).unwrap();
    assert!(!installed_ok(&dir, &st, false));
    assert!(!installed_ok(&dir, &PluginState::default(), false));
}

#[test]
fn compares_versions() {
    assert!(version_at_least("8.0.26", "8.0.26"));
    assert!(version_at_least("8.1", "8.0.26"));
    assert!(version_at_least("10.0.0", "8.0.26"));
    assert!(!version_at_least("8.0.9", "8.0.26"));
    assert!(!version_at_least("", "8.0.26"));
}

// ---------- Plugin-Ablauf (lokaler Testserver) ----------

#[test]
fn cancelled_download_does_not_install_even_with_teamspeak_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let srv = serve_with_cancel(package("1", "win64", b"neu"), "a", Some(cancel.clone()));
    let client = FakeClient::default();
    let mut st = PluginState::default();
    let job = PluginJob {
        url: &srv.url, plugins_dir: tmp.path(), client: &client, connect: None, cancel: &cancel,
        ask: &|_| panic!("TeamSpeak ist geschlossen"),
    };
    let rep = sync_plugin(&job, &mut st);
    assert_eq!(rep.status, PluginStatus::Cancelled);
    assert!(rep.downloaded);
    assert_eq!(st, PluginState::default());
    assert!(!tmp.path().join(PLUGIN_FILE).exists());
    assert!(client.starts.lock().unwrap().is_empty());
}

#[test]
fn pending_backup_blocks_start_and_is_never_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path().join(UPDATE_DIR);
    fs::create_dir(&work).unwrap();
    fs::write(work.join("sicherung"), b"alt").unwrap();
    let client = FakeClient::default();
    let (rep, _) = run("", tmp.path(), &client, true, &mut PluginState::default());
    assert!(rep.block_start && !rep.restarted);
    assert!(install_files(tmp.path(), &[(PLUGIN_FILE.into(), b"neu".to_vec())]).is_err());
    assert_eq!(fs::read(work.join("sicherung")).unwrap(), b"alt");
}

#[test]
fn cancel_during_question_prevents_closing_and_installing() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join(PLUGIN_FILE), b"alt").unwrap();
    let srv = serve(package("2", "win64", b"neu"), "b");
    let client = FakeClient { running: Mutex::new(true), closes: true, ..Default::default() };
    let cancel = AtomicBool::new(false);
    let ask = |_: &str| {
        cancel.store(true, Ordering::SeqCst);
        true
    };
    let job = PluginJob { url: &srv.url, plugins_dir: tmp.path(), client: &client, connect: None, cancel: &cancel, ask: &ask };
    assert_eq!(sync_plugin(&job, &mut PluginState::default()).status, PluginStatus::Cancelled);
    assert_eq!(client.close_calls.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read(tmp.path().join(PLUGIN_FILE)).unwrap(), b"alt");
}

#[test]
fn failed_update_restarts_only_with_verified_old_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let srv = serve(package("1", "win64", b"alt"), "a");
    let client = FakeClient { closes: true, ..Default::default() };
    let mut st = PluginState::default();
    run(&srv.url, dir, &client, true, &mut st);
    let original = st.clone();
    fs::create_dir(dir.join("blockiert")).unwrap();
    let update = package_with("2", "win64", &[("plugins/conan_exiles.dll", b"neu"), ("plugins/blockiert", b"x")]);
    *srv.content.lock().unwrap() = (update, "b".into());
    *client.running.lock().unwrap() = true;
    let (rep, _) = run(&srv.url, dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Outdated);
    assert!(rep.restarted && !rep.block_start);
    assert_eq!(st, original);
    assert!(installed_ok(dir, &st, true));

    fs::write(dir.join(PLUGIN_FILE), b"fremd").unwrap();
    let (rep, _) = run(&srv.url, dir, &client, true, &mut st);
    assert!(rep.block_start && !rep.restarted);
    assert_eq!(client.starts.lock().unwrap().len(), 1);
    assert!(!rep.warnings[0].contains("bleibt"));
    assert_eq!(fs::read(dir.join(PLUGIN_FILE)).unwrap(), b"fremd");
    assert_eq!(st, original);
}

#[test]
fn installs_then_stays_current_then_updates() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("TS3Client").join("plugins");
    let srv = serve(package("8.0.26", "win64", b"DLL-1"), "e1");
    let client = FakeClient::default();
    let mut st = PluginState::default();

    // Erste Installation: Ordner wird angelegt, Hinweis einmalig.
    let (rep, asked) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Installed, "{:?}", rep.warnings);
    assert!(rep.first_install && rep.downloaded && rep.warnings.is_empty() && asked == 0);
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"DLL-1");
    assert_eq!((st.version.as_str(), st.etag.as_str()), ("8.0.26", "\"e1\""));
    assert_eq!(st.files[0].sha256, sha256_hex(b"DLL-1"));

    // Zweiter Lauf: nur HEAD, kein Download.
    let (rep, _) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Current);
    assert!(!rep.downloaded);
    assert_eq!(srv.gets.load(Ordering::SeqCst), 1);

    // DLL verändert: neu laden, obwohl der Server gleich bleibt; kein zweiter Hinweis.
    fs::write(dir.join("conan_exiles.dll"), b"DLL-X").unwrap();
    let (rep, _) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Installed);
    assert!(!rep.first_install);
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"DLL-1");

    // Neue Fassung auf dem Server (neues ETag), TeamSpeak läuft nicht: einfach ersetzen.
    *srv.content.lock().unwrap() = (package("8.0.27", "win64", b"DLL-2"), "e2".into());
    let (rep, asked) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!((rep.status, asked), (PluginStatus::Installed, 0));
    assert_eq!(st.version, "8.0.27");
    assert!(client.starts.lock().unwrap().is_empty(), "TeamSpeak wurde nicht angefasst");
}

#[test]
fn running_teamspeak_is_asked_closed_and_restarted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let srv = serve(package("1.0", "win64", b"alt"), "a");
    let client = FakeClient { closes: true, ..Default::default() };
    let mut st = PluginState::default();
    *client.running.lock().unwrap() = true;
    // Erste Installation bei laufendem TeamSpeak: nichts wird ersetzt, also keine Frage.
    let (rep, asked) = run(&srv.url, &dir, &client, false, &mut st);
    assert_eq!((rep.status, asked), (PluginStatus::Installed, 0));

    // Update bei laufendem TeamSpeak, Spieler sagt Nein: Warnung, alte Datei bleibt.
    *srv.content.lock().unwrap() = (package("1.1", "win64", b"neu"), "b".into());
    let (rep, asked) = run(&srv.url, &dir, &client, false, &mut st);
    assert_eq!((rep.status, asked), (PluginStatus::Outdated, 1));
    assert!(rep.warnings[0].contains("veraltet"), "{:?}", rep.warnings);
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"alt");
    assert_eq!(st.version, "1.0");
    assert_eq!(client.close_calls.load(Ordering::SeqCst), 0);

    // Spieler sagt Ja: schließen, ersetzen, mit Verbindung neu starten.
    let (rep, asked) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!((rep.status, asked), (PluginStatus::Installed, 1));
    assert!(rep.restarted);
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"neu");
    assert_eq!(*client.starts.lock().unwrap(), vec![Some("ts3server://schattenundlicht".to_string())]);
}

#[test]
fn teamspeak_that_does_not_close_leaves_the_old_plugin() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let srv = serve(package("1.0", "win64", b"alt"), "a");
    let client = FakeClient::default();
    let mut st = PluginState::default();
    run(&srv.url, &dir, &client, true, &mut st);
    *client.running.lock().unwrap() = true;
    *srv.content.lock().unwrap() = (package("1.1", "win64", b"neu"), "b".into());
    let (rep, asked) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!((rep.status, asked), (PluginStatus::Outdated, 1));
    assert!(rep.warnings[0].contains("nicht schließen"));
    assert!(client.starts.lock().unwrap().is_empty());
    assert_eq!(st.version, "1.0");
}

#[test]
fn server_problems_become_warnings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let client = FakeClient::default();
    let mut st = PluginState::default();
    // Nichts installiert, Server weg.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/x.ts3_plugin", l.local_addr().unwrap())
    };
    let (rep, _) = run(&dead, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Missing);
    assert!(rep.warnings[0].contains("kann nicht installiert werden"));

    // Installiert, dann Server weg: installierter Stand bleibt.
    let srv = serve(package("2.0", "win64", b"d"), "x");
    run(&srv.url, &dir, &client, true, &mut st);
    let (rep, _) = run(&dead, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Unchecked);
    assert!(rep.warnings[0].contains("installierte Plugin 2.0 bleibt"), "{:?}", rep.warnings);

    // Server liefert ein kaputtes Paket.
    *srv.content.lock().unwrap() = (b"kaputt".to_vec(), "y".into());
    let (rep, _) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Outdated);
    assert!(rep.warnings[0].contains("ungültig"));
    assert_eq!(fs::read(dir.join("conan_exiles.dll")).unwrap(), b"d");
}

#[test]
fn without_etag_the_package_hash_decides() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("plugins");
    let srv = serve(package("3.0", "win64", b"z"), "");
    let client = FakeClient::default();
    let mut st = PluginState::default();
    assert_eq!(run(&srv.url, &dir, &client, true, &mut st).0.status, PluginStatus::Installed);
    let (rep, _) = run(&srv.url, &dir, &client, true, &mut st);
    assert_eq!(rep.status, PluginStatus::Current);
    assert!(rep.downloaded, "ohne ETag muss geladen und verglichen werden");
}

// ---------- Installer ----------

#[test]
fn installer_name_and_spec() {
    assert_eq!(
        installer_file_name("https://files.teamspeak-services.com/releases/client/3.6.2/TeamSpeak3-Client-win64-3.6.2.exe"),
        "TeamSpeak3-Client-win64-3.6.2.exe"
    );
    assert_eq!(installer_file_name("https://x/a b.exe"), "TeamSpeak3-Installer.exe");
    assert_eq!(installer_file_name("https://x/setup.msi"), "TeamSpeak3-Installer.exe");
    assert_eq!(installer_file_name("https://x/..exe"), "TeamSpeak3-Installer.exe");
    let d = crate::core::config::Defaults::embedded();
    let spec = InstallerSpec { url: d.ts3_installer_url, size: d.ts3_installer_size, sha256: d.ts3_installer_sha256 };
    assert!(spec.is_available());
    assert!(!InstallerSpec { url: String::new(), ..spec.clone() }.is_available());
    assert!(!InstallerSpec { sha256: String::new(), ..spec }.is_available());
}

#[test]
fn saves_only_verified_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("downloads").join("setup.exe");
    let data = vec![7u8; 600_000];
    let sha = sha256_hex(&data);
    let cancel = AtomicBool::new(false);
    let mut seen = Vec::new();
    save_verified(&mut Cursor::new(data.clone()), &dest, data.len() as u64, &sha, &cancel, &mut |n| seen.push(n)).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert_eq!(*seen.last().unwrap(), data.len() as u64);
    assert!(file_matches(&dest, data.len() as u64, &sha.to_uppercase()));

    let part = tmp.path().join("downloads").join("bad.exe.part");
    let bad = tmp.path().join("downloads").join("bad.exe");
    let err = save_verified(&mut Cursor::new(data.clone()), &bad, data.len() as u64, &"0".repeat(64), &cancel, &mut |_| {}).unwrap_err();
    assert!(err.contains("Prüfsumme"));
    assert!(!bad.exists() && !part.exists());
    let err = save_verified(&mut Cursor::new(data.clone()), &bad, 100, &sha, &cancel, &mut |_| {}).unwrap_err();
    assert!(err.contains("größer"));
    let err = save_verified(&mut Cursor::new(data[..10].to_vec()), &bad, data.len() as u64, &sha, &cancel, &mut |_| {}).unwrap_err();
    assert!(err.contains("unvollständig"));
    cancel.store(true, Ordering::SeqCst);
    let err = save_verified(&mut Cursor::new(data), &bad, 600_000, &sha, &cancel, &mut |_| {}).unwrap_err();
    assert_eq!(err, "Abgebrochen.");
    assert!(!bad.exists() && !part.exists());
}

#[test]
fn downloads_installer_from_test_url() {
    let tmp = tempfile::tempdir().unwrap();
    let data = b"MZ installer test".repeat(1000);
    let srv = serve(data.clone(), "i");
    let url = srv.url.replace("ts3/conan_exiles-win64.ts3_plugin", "TeamSpeak3-Client-win64-test.exe");
    let cancel = AtomicBool::new(false);
    // is_available verlangt https; für den lokalen Test die Prüfung direkt umgehen.
    let spec = InstallerSpec { url: url.clone(), size: data.len() as u64, sha256: sha256_hex(&data) };
    assert!(download_installer(&spec, tmp.path(), &cancel, &mut |_| {}).unwrap_err().contains("keine Adresse"));
    let dest = tmp.path().join(installer_file_name(&url));
    let resp = http::get(&url).unwrap();
    save_verified(&mut resp.into_reader(), &dest, spec.size, &spec.sha256, &cancel, &mut |_| {}).unwrap();
    assert!(file_matches(&dest, spec.size, &spec.sha256));
    assert_eq!(dest.file_name().unwrap(), "TeamSpeak3-Client-win64-test.exe");

    // Falsche Größe in den Vorgaben: Server-Größe weicht ab, nichts wird geschrieben.
    let wrong = InstallerSpec { url: "https://127.0.0.1:1/x.exe".into(), size: 5, sha256: "0".repeat(64) };
    assert!(download_installer(&wrong, &tmp.path().join("leer"), &cancel, &mut |_| {}).is_err());
    assert!(!tmp.path().join("leer").join("x.exe").exists());
}

// ---------- Live-Test (echter Plugin-Server, einzeln ausführen) ----------

#[test]
#[ignore]
fn live_teamspeak_plugin() {
    let url = crate::core::config::Defaults::embedded().ts3_plugin_url;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("TS3Client").join("plugins");
    let client = FakeClient::default();
    let mut st = PluginState::default();
    let (rep, _) = run(&url, &dir, &client, false, &mut st);
    println!("Erster Lauf: {:?}, Version {}, Dateien {:?}", rep.status, st.version, st.files);
    assert_eq!(rep.status, PluginStatus::Installed, "{:?}", rep.warnings);
    assert!(version_at_least(&st.version, "8.0.26"), "Version {}", st.version);
    let dll = dir.join("conan_exiles.dll");
    assert!(dll.is_file());
    assert!(fs::metadata(&dll).unwrap().len() > 1_000_000);
    assert!(!st.etag.is_empty() || !st.last_modified.is_empty());
    let (rep, _) = run(&url, &dir, &client, false, &mut st);
    println!("Zweiter Lauf: {:?}, heruntergeladen: {}", rep.status, rep.downloaded);
    assert_eq!(rep.status, PluginStatus::Current);
    assert!(!rep.downloaded, "zweiter Lauf ohne erneuten Download");
}

#[test]
fn plugin_installed_by_hand_is_adopted_or_reported_as_outdated() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("TS3Client").join("plugins");
    fs::create_dir_all(&dir).unwrap();
    assert!(!plugin_file_present(&dir));
    fs::write(dir.join(PLUGIN_FILE), b"DLL-1").unwrap();
    assert!(plugin_file_present(&dir));
    let srv = serve(package("8.0.26", "win64", b"DLL-1"), "e1");

    // Gleich wie auf dem Server: Stand übernehmen, ohne zu fragen, zu schließen oder zu kopieren.
    let adopted = compare_foreign(&srv.url, &dir).unwrap().unwrap();
    assert_eq!((adopted.version.as_str(), adopted.etag.as_str()), ("8.0.26", "\"e1\""));
    assert!(installed_ok(&dir, &adopted, true));
    let client = FakeClient::default();
    *client.running.lock().unwrap() = true;
    let mut st = PluginState::default();
    let (rep, asked) = run(&srv.url, &dir, &client, false, &mut st);
    assert_eq!(rep.status, PluginStatus::Current, "{:?}", rep.warnings);
    assert!(!rep.first_install && rep.warnings.is_empty() && asked == 0);
    assert_eq!(st, adopted);

    // Andere Fassung auf dem Server: die neue Version wird gemeldet.
    fs::write(dir.join(PLUGIN_FILE), b"DLL-0").unwrap();
    assert_eq!(compare_foreign(&srv.url, &dir).unwrap(), Err("8.0.26".to_string()));
}
