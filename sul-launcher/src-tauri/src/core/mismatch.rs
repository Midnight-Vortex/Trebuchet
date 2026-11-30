//! E: Modliste aus einem Mod-Mismatch im Spiel-Log lesen (Port von TrebuchetLib/ModMismatchLog.cs).
//! Der Server schickt beim Abweisen alle seine Mods mit Workshop-ID in Ladereihenfolge; das Spiel schreibt sie in
//! ConanSandbox.log als "LogNet: NetConnection::Close() ... from NMT_Failure ModMismatch: Name (id), Name (id), ...".
use regex::Regex;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const CLOSE_MARKER: &str = "from NMT_Failure ModMismatch:";
/// Dieselbe Liste in einer Error-Zeile (bleibt, wenn LogNet auf Fehler gefiltert ist).
const BROADCAST_MARKER: &str = "FailureDetails = ModMismatch, ErrorString = ";
const BROADCAST_END: &str = ", Driver = ";
const FAILURE_MARKER: &str = "Details: ModMismatch Error: '";
const CLOSE_REASON_MARKER: &str = "NMT_CloseReason: (Server Disconnect Reasons) ";
const BROWSE_MARKER: &str = "LogNet: Browse: ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// 0, wenn der Server keine ID genannt hat.
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub log_file: PathBuf,
    /// Zeitpunkt (Unix, UTC) laut Log-Zeitstempel.
    pub time: Option<i64>,
    pub server: String,
    pub mods: Vec<Entry>,
}

impl Report {
    /// Workshop-IDs in Serverreihenfolge, ohne Doppelte und ohne Einträge ohne ID.
    pub fn modlist(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in self.mods.iter().filter(|e| e.id != 0) {
            let id = e.id.to_string();
            if !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    pub fn entries_without_id(&self) -> Vec<String> {
        self.mods.iter().filter(|e| e.id == 0).map(|e| e.name.clone()).collect()
    }
}

fn entry_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Name, dann die ID in Klammern, dann Komma oder Ende. Der kurze Name behält Klammern, die zu ihm gehören.
    RE.get_or_init(|| Regex::new(r"^\s*(?P<name>.*?)\s*\((?P<id>\d{1,20})\)\s*(?:,|$)").unwrap())
}

fn time_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\[(?P<t>\d{4}\.\d{2}\.\d{2}-\d{2}\.\d{2}\.\d{2}):\d{3}\]").unwrap())
}

/// Der Listentext einer Mismatch-Zeile oder None.
pub fn list_text(line: &str) -> Option<&str> {
    if let Some(i) = line.find(CLOSE_MARKER) {
        return Some(&line[i + CLOSE_MARKER.len()..]);
    }
    if let Some(i) = line.find(BROADCAST_MARKER) {
        let list = &line[i + BROADCAST_MARKER.len()..];
        return Some(match list.rfind(BROADCAST_END) {
            Some(end) => &list[..end],
            None => list,
        });
    }
    let i = line.find(FAILURE_MARKER)?;
    let text = line[i + FAILURE_MARKER.len()..].trim_end();
    Some(text.strip_suffix('\'').unwrap_or(text))
}

/// Zerlegt "Name (id), Name (id), ...". Text ohne ID bleibt als ein Eintrag mit ID 0.
pub fn parse_list(text: &str) -> Vec<Entry> {
    let mut list = text.trim();
    if let Some(stripped) = list.strip_suffix('.') {
        list = stripped.trim_end();
    }
    let mut entries = Vec::new();
    let mut position = 0;
    while position < list.len() {
        let Some(m) = entry_regex().captures(&list[position..]) else { break };
        let whole = m.get(0).unwrap();
        if whole.as_str().is_empty() {
            break;
        }
        position += whole.end();
        entries.push(Entry { name: m["name"].trim().to_string(), id: m["id"].parse().unwrap_or(0) });
    }
    let rest = list[position..].trim().trim_matches(',').trim();
    if !rest.is_empty() {
        entries.push(Entry { name: rest.to_string(), id: 0 });
    }
    entries
}

/// Server des Verbindungsversuchs: "NMT_CloseReason: ... 1.2.3.4:7777" oder "LogNet: Browse: 1.2.3.4/Game/...".
fn server_of(line: &str) -> Option<String> {
    if let Some(i) = line.find(CLOSE_REASON_MARKER) {
        return Some(line[i + CLOSE_REASON_MARKER.len()..].trim().to_string());
    }
    let i = line.find(BROWSE_MARKER)?;
    let target = line[i + BROWSE_MARKER.len()..].trim();
    // "Browse: /Game/Maps/..." lädt eine lokale Karte, keinen Server.
    Some(match target.find('/') {
        Some(0) => String::new(),
        Some(slash) => target[..slash].to_string(),
        None => target.to_string(),
    })
}

/// Zeitstempel "[2026.11.06-16.08.52:113]" (UTC) als Unix-Zeit.
pub fn time_of(line: &str) -> Option<i64> {
    let c = time_regex().captures(line)?;
    chrono::NaiveDateTime::parse_from_str(&c["t"], "%Y.%m.%d-%H.%M.%S").ok().map(|t| t.and_utc().timestamp())
}

/// Der letzte Mismatch in den Zeilen. Eine Abweisung schreibt die Liste bis zu dreimal; davon gilt die längste.
/// Ein neuer Verbindungsversuch (Browse oder CloseReason) beginnt eine neue Abweisung.
pub fn find_last<I: IntoIterator<Item = String>>(lines: I, log_file: &Path) -> Option<Report> {
    let mut last: Option<Report> = None;
    let mut server = String::new();
    let mut new_attempt = true;
    for line in lines {
        if let Some(s) = server_of(&line) {
            server = s;
            new_attempt = true;
            continue;
        }
        let Some(text) = list_text(&line) else { continue };
        let mods = parse_list(text);
        if mods.is_empty() {
            continue;
        }
        let longer = last.as_ref().is_none_or(|l| mods.len() > l.mods.len());
        if new_attempt || longer {
            last = Some(Report { log_file: log_file.to_path_buf(), time: time_of(&line), server: server.clone(), mods });
        }
        new_attempt = false;
    }
    last
}

/// <Spiel>\ConanSandbox\Saved\Logs
pub fn client_log_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("ConanSandbox").join("Saved").join("Logs")
}

/// Zeilen einer (evtl. vom Spiel offen gehaltenen) Logdatei, gestreamt. Rust öffnet unter Windows mit
/// FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE.
fn read_lines(path: &Path) -> impl Iterator<Item = String> {
    let reader = fs::File::open(path).ok().map(BufReader::new);
    let mut reader = reader;
    let mut buf = Vec::new();
    std::iter::from_fn(move || {
        let r = reader.as_mut()?;
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string()),
        }
    })
}

/// Der neueste Mismatch in den Logs: neueste Datei zuerst, höchstens max_files Dateien (ConanSandbox*.log).
/// Fehlt der Zeitstempel, gilt die Änderungszeit der Datei.
pub fn find_newest(log_dir: &Path, max_files: usize) -> Option<Report> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(log_dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if !(name.starts_with("conansandbox") && name.ends_with(".log")) {
                return None;
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (modified, path) in files.into_iter().take(max_files) {
        if let Some(mut report) = find_last(read_lines(&path), &path) {
            if report.time.is_none() {
                report.time = modified.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64);
            }
            return Some(report);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, SystemTime};

    // Aus einem echten Enhanced-Log (2026-11-06), gekürzt auf fünf von 64 Mods (Fälle aus ModMismatchLogChecks.cs).
    const CLOSE_LINE: &str = "[2026.11.06-16.08.52:113][996]LogNet: NetConnection::Close() [PendingNetDriver] [NoPC] [No Owner] from NMT_Failure ModMismatch: ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752), Cookies Bits & Bobs Enhanced | 1.0.7 (3738419983), Ostavar: Salon (3734199233), Tot ! Enhanced Module Death 1.0.19 (3769293165).";
    const BROADCAST_LINE: &str = "[2026.11.06-16.08.52:114][996]LogNet: Error: UEngine::BroadcastNetworkFailure: FailureType = PendingConnectionFailure, FailureDetails = ModMismatch, ErrorString = ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752)., Driver = Name:PendingNetDriver Def:GameNetDriver IpNetDriver_2147480524";
    const FAILURE_LINE: &str = "[2026.11.06-16.08.52:114][996]LogNet: NetworkFailure: PendingConnectionFailure, Details: ModMismatch Error: 'ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752).'";

    fn e(name: &str, id: u64) -> Entry {
        Entry { name: name.into(), id }
    }

    fn session() -> Vec<String> {
        [
            "[2026.11.06-16.06.47:768][  0]LogNet: Browse: /Game/Maps/Startup?Name=Player",
            "[2026.11.06-16.08.51:459][981]LogGlobalStatus: UEngine::Browse Started Browse: \"54.38.92.192/Game/Maps/Startup?Name=Player?Password=\"",
            "[2026.11.06-16.08.51:459][981]LogNet: Browse: 54.38.92.192/Game/Maps/Startup?Name=Player?Password=",
            "[2026.11.06-16.08.52:113][996]LogNet: NMT_CloseReason: (Server Disconnect Reasons) 54.38.92.192:7777",
            CLOSE_LINE,
            BROADCAST_LINE,
            FAILURE_LINE,
            "[2026.11.06-16.08.53:001][997]LogNet: Browse: /Game/Maps/MainMenu/MainMenuLevel",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn parses_the_lists() {
        let five = parse_list(list_text(CLOSE_LINE).unwrap());
        assert_eq!(five.iter().map(|x| x.id).collect::<Vec<_>>(), vec![3722388367, 3801774752, 3738419983, 3734199233, 3769293165]);
        assert_eq!(five[0].name, "ModControlPanel (Enhanced)");
        assert_eq!(five[1].name, "Grit & Grease (Weapon Infusions)");
        assert_eq!(five[2].name, "Cookies Bits & Bobs Enhanced | 1.0.7");
        assert_eq!(five[4].name, "Tot ! Enhanced Module Death 1.0.19");

        let broadcast = parse_list(list_text(BROADCAST_LINE).unwrap());
        assert_eq!(broadcast.len(), 2);
        assert_eq!(broadcast[1], e("Grit & Grease (Weapon Infusions)", 3801774752));
        assert_eq!(parse_list(list_text(FAILURE_LINE).unwrap()), broadcast);

        assert!(list_text("[2026.11.06-16.06.46:383][  0]LogMaterial: Error: MaterialInstance [MI_Potato] clearing bHasStaticPermutationResource to avoid shadermap/blendmode mismatch with default material.").is_none());
        assert!(list_text("[2026.11.06-16.08.52:114][996]LogNet: Warning: Network Failure: PendingNetDriver[PendingConnectionFailure]: Server full").is_none());

        let comma = parse_list("Swords, Shields and More (123456789), Lamps (987654321).");
        assert_eq!(comma, vec![e("Swords, Shields and More", 123456789), e("Lamps", 987654321)]);

        let no_id = parse_list("Lamps (987654321), My local mod");
        assert_eq!(no_id, vec![e("Lamps", 987654321), e("My local mod", 0)]);
        let mut mods = vec![e("A", 2), e("B", 1), e("A again", 2)];
        mods.extend(no_id);
        let report = Report { log_file: "ConanSandbox.log".into(), time: None, server: String::new(), mods };
        assert_eq!(report.modlist(), vec!["2", "1", "987654321"]);
        assert_eq!(report.entries_without_id(), vec!["My local mod"]);
        assert!(parse_list("").is_empty());
        assert!(parse_list(" . ").is_empty());
    }

    #[test]
    fn finds_the_last_refusal() {
        let found = find_last(session(), Path::new("ConanSandbox.log")).unwrap();
        assert_eq!(found.server, "54.38.92.192:7777");
        assert_eq!(found.mods.len(), 5);
        assert_eq!(found.log_file, PathBuf::from("ConanSandbox.log"));
        let expected = chrono::NaiveDate::from_ymd_opt(2026, 11, 6).unwrap().and_hms_opt(16, 8, 52).unwrap().and_utc().timestamp();
        assert_eq!(found.time, Some(expected));

        let mut later = session();
        later.push("[2026.11.06-17.00.00:000][  5]LogNet: Browse: 1.2.3.4:7779/Game/Maps/Startup?Name=Player".into());
        later.push(FAILURE_LINE.into());
        let later = find_last(later, Path::new("x.log")).unwrap();
        assert_eq!((later.server.as_str(), later.mods.len()), ("1.2.3.4:7779", 2));
        assert!(find_last(vec!["[2026.11.06-16.08.51:459][981]LogNet: Browse: 1.2.3.4/Game".to_string()], Path::new("x.log")).is_none());
    }

    fn set_mtime(path: &Path, ago: Duration) {
        let f = fs::OpenOptions::new().append(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - ago).unwrap();
    }

    #[test]
    fn reads_newest_logs_while_the_game_writes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(find_newest(&dir.join("fehlt"), 10).is_none());

        let backup = dir.join("ConanSandbox-backup-2026.11.06-16.09.14.log");
        fs::write(&backup, session().join("\r\n")).unwrap();
        set_mtime(&backup, Duration::from_secs(7200));
        let current = dir.join("ConanSandbox.log");
        fs::write(&current, "[2026.11.07-10.00.00:000][  0]LogInit: Display: Starting Game.\n").unwrap();
        set_mtime(&current, Duration::from_secs(3600));
        fs::write(dir.join("notes.txt"), CLOSE_LINE).unwrap();

        let from_backup = find_newest(dir, 10).unwrap();
        assert_eq!(from_backup.log_file, backup);
        assert_eq!(from_backup.mods.len(), 5);
        assert!(find_newest(dir, 1).is_none(), "nur die neuesten Logs");

        // Das Spiel hält sein Log zum Schreiben offen.
        let mut game = fs::OpenOptions::new().append(true).open(&current).unwrap();
        writeln!(game, "[2026.11.07-10.05.00:000][ 50]LogNet: Browse: 9.8.7.6:7777/Game/Maps/Startup?Name=Player").unwrap();
        writeln!(game, "{FAILURE_LINE}").unwrap();
        game.flush().unwrap();
        let from_current = find_newest(dir, 10).unwrap();
        assert_eq!(from_current.server, "9.8.7.6:7777");
        assert_eq!(from_current.mods.len(), 2);
        assert_eq!(from_current.log_file, current);
        drop(game);

        assert!(client_log_dir(Path::new(r"C:\G")).ends_with(r"ConanSandbox\Saved\Logs"));
    }
}
