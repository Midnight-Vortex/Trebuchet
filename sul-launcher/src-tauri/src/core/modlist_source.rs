//! B: Modliste von der Quelle holen (Trebuchet-Sync-JSON oder Steam-Sammlung).
use crate::core::config::ServerConnection;
use crate::core::{http, source};
use serde_json::Value;

pub const COLLECTION_URL: &str = "https://api.steampowered.com/ISteamRemoteStorage/GetCollectionDetails/v1/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Json(String),
    Collection(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceList {
    /// Workshop-IDs in Ladereihenfolge, ohne Doppelte.
    pub mods: Vec<String>,
    /// Einträge, die keine Workshop-ID sind (lokale Pak-Pfade), im Prototyp übersprungen.
    pub skipped: Vec<String>,
    pub connection: Option<ServerConnection>,
    /// Zusatzfelder der Trebuchet-Mod-API; None bei Steam-Sammlung und altem Sync-JSON.
    pub server: Option<ServerInfo>,
}

/// Zustand des Servers laut Mod-API. Unbekannte Werte ergeben Unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerState {
    Online,
    Starting,
    Stopping,
    Stopped,
    Crashed,
    #[default]
    Unknown,
}

/// Geplanter Vorgang des Servers. Unbekannte Werte ergeben None.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PendingAction {
    #[default]
    None,
    Restart,
    Stop,
    Update,
}

/// Feld "Status" der Mod-API. Zeiten als Unix-Sekunden (UTC).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerStatus {
    pub state: ServerState,
    pub players: Option<u32>,
    pub max_players: Option<u32>,
    pub started_utc: Option<i64>,
    pub pending: PendingAction,
    pub pending_at_utc: Option<i64>,
    /// Automatische Neustarts sind bis dahin aufgeschoben.
    pub paused_until_utc: Option<i64>,
    /// Ein Countdown mit Warnungen an die Spieler läuft.
    pub countdown: bool,
}

/// Eintrag in "Mods" der Mod-API.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModInfo {
    pub id: String,
    pub title: String,
    /// time_updated im Workshop (Unix-Sekunden), 0 = unbekannt.
    pub time_updated: i64,
    /// Der Server hat die neue Fassung noch nicht.
    pub needs_update: bool,
}

/// Was die Mod-API außer Modliste und Verbindung liefert.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerInfo {
    /// Anzeigename des Servers ("Name"), leer = unbekannt.
    pub name: String,
    pub status: Option<ServerStatus>,
    pub mods: Vec<ModInfo>,
    /// Lange keine Meldung des Servers: der Status ist unbekannt, die Modliste gilt weiter.
    pub stale: bool,
    pub updated_utc: Option<i64>,
    pub modlist_changed_utc: Option<i64>,
    /// Anzahl lokaler Paks des Servers (nicht im Workshop, für den Client nicht ladbar).
    pub local_mods: u32,
}

pub fn is_workshop_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Art der Quelle aus der URL. Meldungen nennen die Adresse nicht (sie ist fest eingebaut und bleibt verborgen).
pub fn classify(url: &str) -> Result<Source, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("Diese Fassung von Slingshot enthält keine Quelle für die Modliste".into());
    }
    let parsed = url::Url::parse(url).map_err(|_| "Die eingebaute Quelle der Modliste ist keine gültige Adresse.".to_string())?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return Err("Die Quelle muss mit http:// oder https:// beginnen.".into());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if host == "steamcommunity.com" || host.ends_with(".steamcommunity.com") {
        let id = parsed.query_pairs().find(|(k, _)| k == "id").map(|(_, v)| v.trim().to_string());
        return match id {
            Some(id) if is_workshop_id(&id) => Ok(Source::Collection(id)),
            _ => Err("Der Steam-Link enthält keine gültige Sammlungs-ID (?id=...).".into()),
        };
    }
    Ok(Source::Json(url.to_string()))
}

fn get_ci<'a>(obj: &'a Value, key: &str) -> Option<&'a Value> {
    obj.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Anzahl (Spieler, lokale Mods); negative Werte ergeben 0.
fn value_to_count(v: &Value) -> Option<u32> {
    value_to_i64(v).map(|n| n.clamp(0, i64::from(u32::MAX)) as u32)
}

fn value_to_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|x| x != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Zeitpunkt als Unix-Sekunden: ISO 8601 (UTC "…Z" oder mit Versatz; ohne Zone gilt UTC) oder Unix-Zahl.
fn value_to_time(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => {
            let s = s.trim();
            chrono::DateTime::parse_from_rfc3339(s)
                .map(|t| t.timestamp())
                .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").map(|t| t.and_utc().timestamp()))
                .ok()
        }
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn enum_text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default()
}

fn parse_status(obj: &Value) -> ServerStatus {
    let state = match enum_text(get_ci(obj, "State")).as_str() {
        "online" => ServerState::Online,
        "starting" => ServerState::Starting,
        "stopping" => ServerState::Stopping,
        "stopped" => ServerState::Stopped,
        "crashed" => ServerState::Crashed,
        _ => ServerState::Unknown,
    };
    let pending = match enum_text(get_ci(obj, "Pending")).as_str() {
        "restart" => PendingAction::Restart,
        "stop" => PendingAction::Stop,
        "update" => PendingAction::Update,
        _ => PendingAction::None,
    };
    let time = |k: &str| get_ci(obj, k).and_then(value_to_time);
    ServerStatus {
        state,
        players: get_ci(obj, "Players").and_then(value_to_count),
        max_players: get_ci(obj, "MaxPlayers").and_then(value_to_count),
        started_utc: time("StartedUtc"),
        pending,
        pending_at_utc: time("PendingAtUtc"),
        paused_until_utc: time("PausedUntilUtc"),
        countdown: get_ci(obj, "Countdown").and_then(value_to_bool).unwrap_or(false),
    }
}

fn parse_mod_info(obj: &Value) -> Option<ModInfo> {
    let id = get_ci(obj, "Id").and_then(value_to_string).filter(|id| !id.is_empty())?;
    Some(ModInfo {
        id,
        title: get_ci(obj, "Title").and_then(value_to_string).unwrap_or_default(),
        time_updated: get_ci(obj, "TimeUpdated").and_then(value_to_i64).unwrap_or(0),
        needs_update: get_ci(obj, "NeedsUpdate").and_then(value_to_bool).unwrap_or(false),
    })
}

/// Felder, an denen eine Antwort der Mod-API erkannt wird.
const API_FIELDS: [&str; 6] = ["Status", "Mods", "Stale", "UpdatedUtc", "ModlistChangedUtc", "LocalMods"];

/// Zusatzfelder der Trebuchet-Mod-API; None, wenn keines davon (mit Wert) vorkommt. Fehlerhafte Felder werden
/// ausgelassen, statt die Modliste unbrauchbar zu machen.
fn parse_server_info(root: &Value) -> Option<ServerInfo> {
    if !API_FIELDS.iter().any(|k| get_ci(root, k).is_some_and(|v| !v.is_null())) {
        return None;
    }
    let mods = match get_ci(root, "Mods") {
        Some(Value::Array(items)) => items.iter().filter_map(parse_mod_info).collect(),
        _ => Vec::new(),
    };
    Some(ServerInfo {
        name: get_ci(root, "Name").and_then(value_to_string).unwrap_or_default(),
        status: get_ci(root, "Status").filter(|v| v.is_object()).map(parse_status),
        mods,
        stale: get_ci(root, "Stale").and_then(value_to_bool).unwrap_or(false),
        updated_utc: get_ci(root, "UpdatedUtc").and_then(value_to_time),
        modlist_changed_utc: get_ci(root, "ModlistChangedUtc").and_then(value_to_time),
        local_mods: get_ci(root, "LocalMods").and_then(value_to_count).unwrap_or(0),
    })
}

fn push_entry(out: &mut SourceList, entry: String) {
    if entry.is_empty() {
        return;
    }
    if is_workshop_id(&entry) {
        if !out.mods.contains(&entry) {
            out.mods.push(entry);
        }
    } else {
        out.skipped.push(entry);
    }
}

/// JSON im Trebuchet-Sync-Format: {"Modlist": [...], "ClientConnections": [{"Name","IpAddress","Port","Password"}]},
/// von der Trebuchet-Mod-API zusätzlich Status, Mods, Stale, UpdatedUtc, ModlistChangedUtc und LocalMods.
pub fn parse_json(text: &str) -> Result<SourceList, String> {
    let root: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("Die Modliste ist kein gültiges JSON ({e})."))?;
    let list = get_ci(&root, "Modlist").ok_or("Die Modliste enthält kein Feld \"Modlist\".")?;
    let mut out = SourceList::default();
    match list {
        Value::Array(items) => {
            for item in items {
                if let Some(s) = value_to_string(item) {
                    push_entry(&mut out, s);
                }
            }
        }
        Value::Null => {}
        _ => return Err("Das Feld \"Modlist\" ist keine Liste.".into()),
    }
    if let Some(Value::Array(conns)) = get_ci(&root, "ClientConnections") {
        if let Some(first) = conns.first() {
            let text = |k: &str| get_ci(first, k).and_then(value_to_string).unwrap_or_default();
            let port = get_ci(first, "Port")
                .and_then(value_to_string)
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(7777);
            let conn = ServerConnection { name: text("Name"), address: text("IpAddress"), port, password: text("Password") };
            if conn.is_set() {
                out.connection = Some(conn);
            }
        }
    }
    out.server = parse_server_info(&root);
    Ok(out)
}

/// Antwort von GetCollectionDetails: Kinder nach sortorder, nur filetype 0.
pub fn parse_collection(text: &str) -> Result<SourceList, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("Antwort von Steam unlesbar ({e})."))?;
    let details = root
        .get("response")
        .and_then(|r| r.get("collectiondetails"))
        .and_then(|d| d.get(0))
        .ok_or("Antwort von Steam enthält keine Sammlung.")?;
    if details.get("result").and_then(Value::as_i64) != Some(1) {
        return Err("Die Steam-Sammlung wurde nicht gefunden oder ist nicht öffentlich.".into());
    }
    let mut children: Vec<(i64, String)> = details
        .get("children")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|c| c.get("filetype").and_then(Value::as_i64).unwrap_or(0) == 0)
                .filter_map(|c| {
                    let id = c.get("publishedfileid").and_then(value_to_string)?;
                    let order = c.get("sortorder").and_then(Value::as_i64).unwrap_or(i64::MAX);
                    Some((order, id))
                })
                .collect()
        })
        .unwrap_or_default();
    children.sort_by_key(|(order, _)| *order);
    let mut out = SourceList::default();
    for (_, id) in children {
        push_entry(&mut out, id);
    }
    Ok(out)
}

/// Holt die Liste von der Quelle.
/// Fehlermeldungen enthalten die Adresse nicht (auch nicht aus HTTP-Fehlern).
pub fn fetch(url: &str) -> Result<SourceList, String> {
    let result = match classify(url)? {
        Source::Json(u) => http::get_json_text(&u, 10 * 1024 * 1024)
            .map_err(|e| {
                // Mod-API: 404 {"error":"no data"} heißt, Trebuchet hat noch nichts gesendet.
                if e.ends_with("Fehler 404") {
                    "Der Server hat noch keine Modliste gemeldet (Fehler 404)".to_string()
                } else {
                    e
                }
            })
            .and_then(|text| parse_json(&text)),
        Source::Collection(id) => {
            let form = vec![("collectioncount".to_string(), "1".to_string()), ("publishedfileids[0]".to_string(), id)];
            http::post_form(COLLECTION_URL, &form).and_then(|text| parse_collection(&text))
        }
    };
    result.map_err(|e| source::redact(&e, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sources() {
        assert!(classify("  ").is_err());
        assert!(classify("ftp://x/y").is_err());
        assert!(classify("kein link").is_err());
        assert_eq!(
            classify("https://steamcommunity.com/sharedfiles/filedetails/?id=3326046488&searchtext=").unwrap(),
            Source::Collection("3326046488".into())
        );
        assert!(classify("https://steamcommunity.com/sharedfiles/filedetails/?id=abc").is_err());
        assert_eq!(classify("https://example.org/sul.json").unwrap(), Source::Json("https://example.org/sul.json".into()));
    }

    #[test]
    fn parses_trebuchet_json_case_insensitive() {
        let text = r#"{"modlist":["880454836"," 1159180273 ",880454836,"C:\\Mods\\local.pak",""],
            "clientConnections":[{"name":"SuL","ipAddress":"1.2.3.4","port":"7779","password":"geheim"},{"Name":"B","IpAddress":"5.6.7.8","Port":1}],
            "SyncURL":""}"#;
        let l = parse_json(text).unwrap();
        assert_eq!(l.mods, vec!["880454836", "1159180273"]);
        assert_eq!(l.skipped, vec!["C:\\Mods\\local.pak"]);
        let c = l.connection.unwrap();
        assert_eq!((c.name.as_str(), c.address.as_str(), c.port, c.password.as_str()), ("SuL", "1.2.3.4", 7779, "geheim"));

        let bom = "\u{feff}{\"Modlist\":null,\"ClientConnections\":null}";
        assert_eq!(parse_json(bom).unwrap(), SourceList::default());
        assert!(parse_json("{}").is_err());
        assert!(parse_json("[1]").is_err());
        assert!(parse_json(r#"{"Modlist":"x"}"#).is_err());
    }

    #[test]
    fn old_sync_json_has_no_server_info() {
        let l = parse_json(r#"{"Modlist":["880454836"],"ClientConnections":[]}"#).unwrap();
        assert_eq!(l.mods, vec!["880454836"]);
        assert!(l.server.is_none());
        // Zusatzfelder nur mit null zählen nicht.
        assert!(parse_json(r#"{"Modlist":["1"],"Status":null,"Mods":null,"Stale":null}"#).unwrap().server.is_none());
    }

    /// Antwort von index.php der Trebuchet-Mod-API (Beispiel aus ModAPI/README.md).
    const API_ANSWER: &str = r#"{
        "Modlist": ["2886779102", "880454836"],
        "ClientConnections": [ { "Name": "Schatten und Licht", "IpAddress": "54.38.92.192", "Port": 7777, "Password": "" } ],
        "Server": "sul", "Name": "Schatten und Licht",
        "LocalMods": 2,
        "Mods": [ { "Id": "2886779102", "Title": "SuL Core", "TimeUpdated": 1764500000, "NeedsUpdate": false },
                  { "Id": "880454836", "Title": "Pippi", "TimeUpdated": 1764510000, "NeedsUpdate": true } ],
        "Status": { "State": "Online", "Players": 12, "MaxPlayers": 40, "StartedUtc": "2026-11-30T17:00:00Z",
                    "Pending": "Restart", "PendingAtUtc": "2026-11-30T22:00:00Z", "PausedUntilUtc": null, "Countdown": false },
        "UpdatedUtc": "2026-11-30T18:00:01Z",
        "ModlistChangedUtc": "2026-11-29T10:12:00Z",
        "Stale": false
    }"#;

    fn utc(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    #[test]
    fn parses_mod_api_fields() {
        let l = parse_json(API_ANSWER).unwrap();
        assert_eq!(l.mods, vec!["2886779102", "880454836"]);
        assert_eq!(l.connection.as_ref().unwrap().address, "54.38.92.192");
        let s = l.server.unwrap();
        assert_eq!(s.name, "Schatten und Licht");
        assert_eq!(s.local_mods, 2);
        assert!(!s.stale);
        assert_eq!(s.updated_utc, Some(utc("2026-11-30T18:00:01Z")));
        assert_eq!(s.modlist_changed_utc, Some(utc("2026-11-29T10:12:00Z")));
        assert_eq!(
            s.mods,
            vec![
                ModInfo { id: "2886779102".into(), title: "SuL Core".into(), time_updated: 1_764_500_000, needs_update: false },
                ModInfo { id: "880454836".into(), title: "Pippi".into(), time_updated: 1_764_510_000, needs_update: true },
            ]
        );
        assert_eq!(
            s.status.unwrap(),
            ServerStatus {
                state: ServerState::Online,
                players: Some(12),
                max_players: Some(40),
                started_utc: Some(utc("2026-11-30T17:00:00Z")),
                pending: PendingAction::Restart,
                pending_at_utc: Some(utc("2026-11-30T22:00:00Z")),
                paused_until_utc: None,
                countdown: false,
            }
        );
    }

    #[test]
    fn stale_answer_keeps_modlist() {
        let text = r#"{"Modlist":["1","2"],"ClientConnections":[],"Status":{"State":"Unknown","Players":3,"MaxPlayers":40,
            "Pending":"None","PendingAtUtc":null},"UpdatedUtc":"2026-11-30T10:00:00Z","Stale":true,"LocalMods":0,"Mods":[]}"#;
        let l = parse_json(text).unwrap();
        assert_eq!(l.mods, vec!["1", "2"]);
        assert!(l.connection.is_none(), "ohne Adresse keine Verbindung");
        let s = l.server.unwrap();
        assert!(s.stale);
        let st = s.status.unwrap();
        assert_eq!((st.state, st.pending, st.pending_at_utc), (ServerState::Unknown, PendingAction::None, None));
        // Nur Stale reicht, um die Antwort als Mod-API zu erkennen.
        assert!(parse_json(r#"{"Modlist":["1"],"Stale":true}"#).unwrap().server.unwrap().stale);
    }

    #[test]
    fn unknown_and_odd_values_are_lenient() {
        let text = r#"{"modlist":["1"],"status":{"state":"Exploded","players":"7","maxPlayers":-3,"pending":"Teleport",
            "pendingAtUtc":"morgen","startedUtc":"2026-11-30T17:00:00","countdown":"true","PausedUntilUtc":"2026-11-30T19:00:00+01:00"},
            "mods":[{"id":880454836,"needsUpdate":1},{"Title":"ohne Id"},"kaputt",{"Id":"2","TimeUpdated":"x","NeedsUpdate":"vielleicht"}],
            "stale":"nein","localMods":"x","updatedUtc":1764525600,"Extra":{"neu":true}}"#;
        let s = parse_json(text).unwrap().server.unwrap();
        let st = s.status.clone().unwrap();
        assert_eq!(st.state, ServerState::Unknown);
        assert_eq!(st.pending, PendingAction::None);
        assert_eq!((st.players, st.max_players), (Some(7), Some(0)));
        assert_eq!(st.pending_at_utc, None);
        assert_eq!(st.started_utc, Some(utc("2026-11-30T17:00:00Z")), "ohne Zone gilt UTC");
        assert_eq!(st.paused_until_utc, Some(utc("2026-11-30T18:00:00Z")));
        assert!(st.countdown);
        assert_eq!(s.mods.len(), 2, "Einträge ohne Id oder ohne Objekt fallen weg");
        assert_eq!((s.mods[0].id.as_str(), s.mods[0].needs_update, s.mods[0].title.as_str()), ("880454836", true, ""));
        assert_eq!((s.mods[1].time_updated, s.mods[1].needs_update), (0, false));
        assert!(!s.stale);
        assert_eq!(s.local_mods, 0);
        assert_eq!(s.updated_utc, Some(1_764_525_600));

        // Felder mit falschem Typ machen die Modliste nicht unbrauchbar.
        let l = parse_json(r#"{"Modlist":["1"],"Status":"Online","Mods":{"a":1},"LocalMods":5}"#).unwrap();
        let s = l.server.unwrap();
        assert!(s.status.is_none() && s.mods.is_empty());
        assert_eq!(s.local_mods, 5);
    }

    #[test]
    fn fetch_errors_do_not_reveal_the_source() {
        let e = fetch("").unwrap_err();
        assert!(e.contains("keine Quelle"), "{e}");
        let e = fetch("https://geheim.invalid/modapi/?server=sul").unwrap_err();
        assert!(!e.contains("geheim") && !e.contains("modapi"), "{e}");
        let e = classify("https://[kaputt").unwrap_err();
        assert!(!e.contains("kaputt"), "{e}");
    }

    /// Netztest gegen die eingebaute Quelle: Antwort lesbar, sonst eine Meldung ohne Adresse.
    /// cargo test --lib live_source -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_source() {
        let url = source::url();
        if url.is_empty() {
            return;
        }
        match fetch(&url) {
            Ok(l) => println!("{} Mods, Zusatzfelder der Mod-API: {:?}", l.mods.len(), l.server.map(|s| s.status)),
            Err(e) => {
                println!("Meldung: {e}");
                let host = url::Url::parse(&url).unwrap().host_str().unwrap().to_string();
                assert!(!e.contains(&host), "{e}");
            }
        }
    }

    /// Netztest: GetCollectionDetails antwortet und wird gelesen (eine Mod-ID ist keine Sammlung). cargo test -- --ignored
    #[test]
    #[ignore]
    fn live_collection_request() {
        let form = vec![("collectioncount".to_string(), "1".to_string()), ("publishedfileids[0]".to_string(), "880454836".to_string())];
        let text = http::post_form(COLLECTION_URL, &form).unwrap();
        assert!(text.contains("collectiondetails"), "{text}");
        match parse_collection(&text) {
            Ok(l) => assert!(l.mods.is_empty()),
            Err(e) => assert!(e.contains("Sammlung"), "{e}"),
        }
    }

    #[test]
    fn parses_collection_sorted() {
        let text = r#"{"response":{"result":1,"resultcount":1,"collectiondetails":[{"publishedfileid":"99","result":1,"children":[
            {"publishedfileid":"30","sortorder":3,"filetype":0},
            {"publishedfileid":"10","sortorder":1,"filetype":0},
            {"publishedfileid":"77","sortorder":2,"filetype":2},
            {"publishedfileid":"20","sortorder":2,"filetype":0}]}]}}"#;
        assert_eq!(parse_collection(text).unwrap().mods, vec!["10", "20", "30"]);

        let missing = r#"{"response":{"result":1,"resultcount":1,"collectiondetails":[{"publishedfileid":"99","result":9}]}}"#;
        assert!(parse_collection(missing).is_err());
        let empty = r#"{"response":{"result":1,"resultcount":1,"collectiondetails":[{"publishedfileid":"99","result":1}]}}"#;
        assert!(parse_collection(empty).unwrap().mods.is_empty());
    }
}
