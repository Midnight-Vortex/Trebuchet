//! Serverstatus aus der Trebuchet-Mod-API für die Hauptansicht (vor dem Start): Statuszeile und Hinweise.
use crate::core::fsutil;
use crate::core::modlist_source::{PendingAction, ServerInfo, ServerState};
use chrono::{Local, TimeZone};
use serde::Serialize;

/// Ab so wenigen Sekunden bis zum geplanten Vorgang wird die Zeile als Warnung gezeigt.
const SOON_SECS: i64 = 15 * 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ServerView {
    /// Statuszeile, z. B. "Server online · 12 / 40 Spieler · Neustart um 22:00 Uhr".
    pub line: String,
    /// "ok", "warn" oder leer.
    pub kind: String,
    /// Einzelheiten für den Tooltip (Name, seit wann online, letzte Meldung).
    pub detail: String,
    /// Hinweise vor dem Start: Mod-Updates, die der Server noch nicht hat; lokale Mods des Servers.
    pub notices: Vec<String>,
}

fn local(unix: i64) -> Option<chrono::DateTime<Local>> {
    Local.timestamp_opt(unix, 0).single()
}

/// Uhrzeit, bei anderem Tag mit Datum: "22:00 Uhr" oder "01.12. 04:00 Uhr".
fn clock(at: i64, now: i64) -> String {
    match (local(at), local(now)) {
        (Some(a), Some(n)) if a.date_naive() == n.date_naive() => a.format("%H:%M Uhr").to_string(),
        (Some(a), _) => a.format("%d.%m. %H:%M Uhr").to_string(),
        _ => String::new(),
    }
}

/// Zeitpunkt eines geplanten Vorgangs: "gleich", "in 12 Min." oder "um 22:00 Uhr" / "am 01.12. 04:00 Uhr".
fn when(at: i64, now: i64) -> String {
    let secs = at - now;
    if secs <= 60 {
        "gleich".into()
    } else if secs < 3600 {
        format!("in {} Min.", (secs + 59) / 60)
    } else {
        let c = clock(at, now);
        if c.contains('.') {
            format!("am {c}")
        } else {
            format!("um {c}")
        }
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        one.to_string()
    } else {
        many.replace("{n}", &n.to_string())
    }
}

fn title_list(titles: &[String]) -> String {
    let mut s = titles.iter().take(3).map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ");
    if titles.len() > 3 {
        s.push_str(&format!(" und {} weitere", titles.len() - 3));
    }
    s
}

/// Hinweise zu den Mods des Servers (gelten auch bei veraltetem Status: die Modliste bleibt gültig).
fn notices(info: &ServerInfo) -> Vec<String> {
    let mut out = Vec::new();
    let pending: Vec<String> = info
        .mods
        .iter()
        .filter(|m| m.needs_update)
        .map(|m| if m.title.trim().is_empty() { m.id.clone() } else { m.title.trim().to_string() })
        .collect();
    if !pending.is_empty() {
        out.push(format!(
            "{} ({}). Er aktualisiert in Kürze; bis dahin ist ein Mod-Mismatch möglich.",
            plural(pending.len(), "Der Server hat ein Mod-Update noch nicht", "Der Server hat {n} Mod-Updates noch nicht"),
            title_list(&pending)
        ));
    }
    if info.local_mods > 0 {
        out.push(plural(
            info.local_mods as usize,
            "Der Server nutzt einen lokalen Mod außerhalb des Workshops. Slingshot kann ihn nicht laden; ein Mod-Mismatch ist möglich.",
            "Der Server nutzt {n} lokale Mods außerhalb des Workshops. Slingshot kann sie nicht laden; ein Mod-Mismatch ist möglich.",
        ));
    }
    out
}

pub fn describe(info: &ServerInfo, now: i64) -> ServerView {
    let mut detail = Vec::new();
    if !info.name.trim().is_empty() {
        detail.push(info.name.trim().to_string());
    }
    let status = info.status.clone().unwrap_or_default();
    let state = if info.stale { ServerState::Unknown } else { status.state };
    let mut parts: Vec<String> = Vec::new();
    let mut kind = "";
    match state {
        ServerState::Online => {
            parts.push("Server online".into());
            kind = "ok";
            match (status.players, status.max_players) {
                (Some(p), Some(m)) if m > 0 => parts.push(format!("{p} / {m} Spieler")),
                (Some(p), _) => parts.push(format!("{p} Spieler")),
                _ => {}
            }
            let label = match status.pending {
                PendingAction::None => None,
                PendingAction::Restart => Some("Neustart"),
                PendingAction::Update => Some("Update-Neustart"),
                PendingAction::Stop => Some("Abschaltung"),
            };
            if let Some(label) = label {
                match status.pending_at_utc {
                    Some(at) => {
                        parts.push(format!("{label} {}", when(at, now)));
                        if at - now <= SOON_SECS || status.countdown {
                            kind = "warn";
                        }
                    }
                    None => parts.push(format!("{label} geplant")),
                }
                if status.pending == PendingAction::Stop {
                    kind = "warn";
                }
            } else if let Some(until) = status.paused_until_utc.filter(|u| *u > now) {
                parts.push(format!("Neustarts aufgeschoben bis {}", clock(until, now)));
            }
            if let Some(started) = status.started_utc.filter(|s| *s > 0 && *s <= now) {
                detail.push(format!("Online seit {}", fsutil::format_date_time(started)));
            }
        }
        ServerState::Starting => parts.push("Server startet gerade".into()),
        ServerState::Stopping => {
            parts.push("Server fährt herunter".into());
            kind = "warn";
        }
        ServerState::Stopped => {
            parts.push("Server ist aus".into());
            kind = "warn";
        }
        ServerState::Crashed => {
            parts.push("Server abgestürzt".into());
            kind = "warn";
        }
        ServerState::Unknown => parts.push("Serverstatus unbekannt".into()),
    }
    if let Some(updated) = info.updated_utc.filter(|u| *u > 0) {
        detail.push(if info.stale {
            format!("Der Server hat sich seit {} nicht gemeldet.", fsutil::format_date_time(updated))
        } else {
            format!("Letzte Meldung: {}", fsutil::format_date_time(updated))
        });
    }
    if let Some(changed) = info.modlist_changed_utc.filter(|c| *c > 0) {
        detail.push(format!("Modliste zuletzt geändert: {}", fsutil::format_date_time(changed)));
    }
    ServerView { line: parts.join(" · "), kind: kind.into(), detail: detail.join("\n"), notices: notices(info) }
}

/// Die Quelle war nicht abrufbar (Meldung ohne Adresse).
pub fn unavailable(error: &str) -> ServerView {
    ServerView { line: "Serverstatus nicht abrufbar".into(), kind: String::new(), detail: error.to_string(), notices: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::modlist_source::{parse_json, ModInfo, ServerStatus};

    const NOW: i64 = 1_764_525_600; // 2025-11-30T18:00:00Z

    fn online(players: u32) -> ServerInfo {
        ServerInfo {
            name: "Schatten und Licht".into(),
            status: Some(ServerStatus {
                state: ServerState::Online,
                players: Some(players),
                max_players: Some(40),
                started_utc: Some(NOW - 3600),
                ..Default::default()
            }),
            updated_utc: Some(NOW - 30),
            ..Default::default()
        }
    }

    #[test]
    fn online_with_players_and_planned_restart() {
        let v = describe(&online(12), NOW);
        assert_eq!(v.line, "Server online · 12 / 40 Spieler");
        assert_eq!(v.kind, "ok");
        assert!(v.detail.starts_with("Schatten und Licht\nOnline seit "), "{}", v.detail);
        assert!(v.notices.is_empty());

        let mut info = online(3);
        let s = info.status.as_mut().unwrap();
        s.pending = PendingAction::Restart;
        s.pending_at_utc = Some(NOW + 4 * 3600);
        let v = describe(&info, NOW);
        assert_eq!(v.line, format!("Server online · 3 / 40 Spieler · Neustart {}", when(NOW + 4 * 3600, NOW)));
        assert!(v.line.contains(" um ") || v.line.contains(" am "), "{}", v.line);
        assert_eq!(v.kind, "ok");

        // Kurz davor: Minuten und Warnung.
        info.status.as_mut().unwrap().pending_at_utc = Some(NOW + 10 * 60);
        let v = describe(&info, NOW);
        assert!(v.line.ends_with("Neustart in 10 Min."), "{}", v.line);
        assert_eq!(v.kind, "warn");
        info.status.as_mut().unwrap().pending_at_utc = Some(NOW - 5);
        assert!(describe(&info, NOW).line.ends_with("Neustart gleich"));

        // Ohne Zeit; Update und Abschaltung.
        let s = info.status.as_mut().unwrap();
        s.pending_at_utc = None;
        s.pending = PendingAction::Update;
        assert!(describe(&info, NOW).line.ends_with("Update-Neustart geplant"));
        info.status.as_mut().unwrap().pending = PendingAction::Stop;
        let v = describe(&info, NOW);
        assert!(v.line.ends_with("Abschaltung geplant"));
        assert_eq!(v.kind, "warn");
    }

    #[test]
    fn postponed_restarts_without_pending() {
        let mut info = online(1);
        info.status.as_mut().unwrap().paused_until_utc = Some(NOW + 2 * 3600);
        assert!(describe(&info, NOW).line.contains("Neustarts aufgeschoben bis "));
        info.status.as_mut().unwrap().paused_until_utc = Some(NOW - 1);
        assert_eq!(describe(&info, NOW).line, "Server online · 1 / 40 Spieler");
    }

    #[test]
    fn stale_or_unknown_means_unknown_state() {
        let mut info = online(12);
        info.stale = true;
        let v = describe(&info, NOW);
        assert_eq!(v.line, "Serverstatus unbekannt");
        assert_eq!(v.kind, "");
        assert!(v.detail.contains("nicht gemeldet"), "{}", v.detail);

        let unknown = ServerInfo { status: Some(ServerStatus::default()), ..Default::default() };
        assert_eq!(describe(&unknown, NOW).line, "Serverstatus unbekannt");
        assert_eq!(describe(&ServerInfo::default(), NOW).line, "Serverstatus unbekannt");
    }

    #[test]
    fn other_states() {
        for (state, line, kind) in [
            (ServerState::Starting, "Server startet gerade", ""),
            (ServerState::Stopping, "Server fährt herunter", "warn"),
            (ServerState::Stopped, "Server ist aus", "warn"),
            (ServerState::Crashed, "Server abgestürzt", "warn"),
        ] {
            let info = ServerInfo { status: Some(ServerStatus { state, players: Some(5), ..Default::default() }), ..Default::default() };
            let v = describe(&info, NOW);
            assert_eq!((v.line.as_str(), v.kind.as_str()), (line, kind));
        }
    }

    #[test]
    fn notices_for_mod_updates_and_local_mods() {
        let mut info = online(0);
        info.mods = vec![
            ModInfo { id: "1".into(), title: "Alpha".into(), time_updated: 5, needs_update: true },
            ModInfo { id: "2".into(), title: "Beta".into(), time_updated: 5, needs_update: false },
        ];
        let v = describe(&info, NOW);
        assert_eq!(v.notices.len(), 1);
        assert!(v.notices[0].starts_with("Der Server hat ein Mod-Update noch nicht (\"Alpha\")"), "{}", v.notices[0]);
        assert!(v.notices[0].contains("Mod-Mismatch"));

        info.mods = (1..=5).map(|i| ModInfo { id: i.to_string(), needs_update: true, ..Default::default() }).collect();
        info.local_mods = 2;
        info.stale = true; // Hinweise bleiben auch bei unbekanntem Status
        let v = describe(&info, NOW);
        assert_eq!(v.notices.len(), 2);
        assert!(v.notices[0].starts_with("Der Server hat 5 Mod-Updates noch nicht (\"1\", \"2\", \"3\" und 2 weitere)"), "{}", v.notices[0]);
        assert!(v.notices[1].starts_with("Der Server nutzt 2 lokale Mods"), "{}", v.notices[1]);
        info.local_mods = 1;
        assert!(describe(&info, NOW).notices[1].starts_with("Der Server nutzt einen lokalen Mod"));
    }

    #[test]
    fn describes_api_answer_end_to_end() {
        let text = r#"{"Modlist":["2886779102"],"Name":"Schatten und Licht","LocalMods":1,
            "Mods":[{"Id":"2886779102","Title":"SuL Core","TimeUpdated":1764500000,"NeedsUpdate":true}],
            "Status":{"State":"Online","Players":12,"MaxPlayers":40,"Pending":"Restart","PendingAtUtc":"2025-11-30T22:00:00Z"},
            "UpdatedUtc":"2025-11-30T17:59:30Z","Stale":false}"#;
        let info = parse_json(text).unwrap().server.unwrap();
        let v = describe(&info, NOW);
        assert_eq!(v.line, format!("Server online · 12 / 40 Spieler · Neustart {}", when(NOW + 4 * 3600, NOW)));
        assert_eq!(v.notices.len(), 2);
        assert_eq!(unavailable("Fehler 404").line, "Serverstatus nicht abrufbar");
    }
}
