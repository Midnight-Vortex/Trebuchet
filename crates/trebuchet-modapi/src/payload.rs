//! What `push.php` receives (version 1 of the API, `ModApiPayload`, `ModApiPayloadBuilder`). The names are those of
//! the C# records (PascalCase); mod IDs are text, JSON readers lose digits above 2^53.

use crate::rules;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use trebuchet_discord::actions::BotModVersion;
use trebuchet_discord::status_message::{BotPendingAction, BotServerState, BotServerStatus};

pub const API_VERSION: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModApiConnection {
    pub ip_address: String,
    pub port: i32,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModApiMod {
    pub id: String,
    pub title: String,
    pub time_updated: u64,
    pub needs_update: bool,
    /// The workshop picture for the status page ([`rules::clean_preview`]; empty when there is none).
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModApiStatus {
    pub state: String,
    pub players: i32,
    pub max_players: i32,
    pub started_utc: Option<String>,
    pub pending: String,
    pub pending_at_utc: Option<String>,
    pub paused_until_utc: Option<String>,
    pub countdown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ModApiPayload {
    pub version: i32,
    pub server: String,
    pub name: String,
    pub connection: ModApiConnection,
    pub modlist: Vec<String>,
    pub local_mods: i32,
    pub mods: Vec<ModApiMod>,
    pub status: ModApiStatus,
    pub sent_utc: String,
}

impl ModApiPayload {
    /// One line of JSON, as the C# serializer writes it.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the payload is plain data")
    }
}

/// What the server instance runs (`ModApiServerInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModApiServerInfo {
    /// The entries of the mod list the instance starts with, in server order (IDs or paths).
    pub mod_list: Vec<String>,
    pub server_name: String,
    pub port: i32,
    pub password: String,
}

/// The values of one push.
pub struct BuildInput<'a> {
    pub server_id: &'a str,
    pub info: &'a ModApiServerInfo,
    /// The name of the status, before the save's server name.
    pub status_name: Option<&'a str>,
    /// The address players connect to; one the API would refuse is sent empty (no connection).
    pub address: &'a str,
    pub send_password: bool,
    /// The last mod versions the update check found, `None` when it has not run yet.
    pub versions: Option<&'a [BotModVersion]>,
    /// The state of the instance, `None` when the launcher does not know it (sent as stopped).
    pub status: Option<&'a BotServerStatus>,
    pub now: DateTime<Utc>,
}

/// `ModApiPayloadBuilder.Build`: no I/O, the same input gives the same JSON. `None` for a server ID the API refuses.
pub fn build(input: &BuildInput<'_>) -> Option<ModApiPayload> {
    if !rules::is_valid_server_id(input.server_id) {
        return None;
    }
    // Only Steam Workshop mods go out, in the order of the server. A local pak is counted, its path never leaves.
    let mut modlist = Vec::with_capacity(input.info.mod_list.len());
    let mut seen = HashSet::new();
    let mut local_mods = 0;
    for entry in input.info.mod_list.iter().map(|e| e.trim()).filter(|e| !e.is_empty()) {
        match trebuchet_data::modlist::try_parse_mod_id(entry).filter(|&id| id > 0) {
            Some(id) => {
                if seen.insert(id) {
                    modlist.push(id.to_string());
                }
            }
            None => local_mods += 1,
        }
    }
    let order: HashMap<&str, usize> = modlist.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let mut mods: Vec<(usize, ModApiMod)> = Vec::new();
    let mut taken = HashSet::new();
    for version in input.versions.unwrap_or_default() {
        let id = version.id.to_string();
        if let Some(&index) = order.get(id.as_str())
            && taken.insert(version.id)
        {
            let title = rules::clean(&version.title, rules::MAX_TITLE_LENGTH);
            let preview = rules::clean_preview(&version.preview_url);
            mods.push((
                index,
                ModApiMod {
                    id,
                    title,
                    time_updated: version.time_updated,
                    needs_update: version.needs_update,
                    preview,
                },
            ));
        }
    }
    mods.sort_by_key(|(index, _)| *index);

    let mut name = rules::clean(input.status_name.unwrap_or_default(), rules::MAX_NAME_LENGTH);
    if name.is_empty() {
        name = rules::clean(&input.info.server_name, rules::MAX_NAME_LENGTH);
    }
    if name.is_empty() {
        name = input.server_id.to_string();
    }
    let host = input.address.trim();
    let host = if rules::is_valid_host(host) { host.to_string() } else { String::new() };
    let password = if input.send_password {
        rules::clean(&input.info.password, rules::MAX_PASSWORD_LENGTH)
    } else {
        String::new()
    };
    Some(ModApiPayload {
        version: API_VERSION,
        server: input.server_id.to_string(),
        name,
        connection: ModApiConnection { ip_address: host, port: input.info.port, password },
        modlist,
        local_mods,
        mods: mods.into_iter().map(|(_, m)| m).collect(),
        status: build_status(input.status),
        sent_utc: rules::format_utc(Some(input.now)).unwrap_or_default(),
    })
}

/// `BuildStatus`: the enum names as text; without a status the server counts as stopped.
pub fn build_status(status: Option<&BotServerStatus>) -> ModApiStatus {
    let Some(status) = status else {
        return ModApiStatus {
            state: state_name(BotServerState::Stopped).into(),
            players: 0,
            max_players: 0,
            started_utc: None,
            pending: pending_name(BotPendingAction::None).into(),
            pending_at_utc: None,
            paused_until_utc: None,
            countdown: false,
        };
    };
    ModApiStatus {
        state: state_name(status.state).into(),
        players: status.players.max(0),
        max_players: status.max_players.max(0),
        started_utc: rules::format_utc(status.started),
        pending: pending_name(status.pending).into(),
        pending_at_utc: rules::format_utc(status.pending_at),
        paused_until_utc: rules::format_utc(status.paused_until),
        countdown: status.countdown,
    }
}

/// The names `push.php` accepts (`MODAPI_STATES`).
pub fn state_name(state: BotServerState) -> &'static str {
    match state {
        BotServerState::Stopped => "Stopped",
        BotServerState::Starting => "Starting",
        BotServerState::Online => "Online",
        BotServerState::Stopping => "Stopping",
        BotServerState::Crashed => "Crashed",
    }
}

/// The names `push.php` accepts (`MODAPI_PENDING`).
pub fn pending_name(pending: BotPendingAction) -> &'static str {
    match pending {
        BotPendingAction::None => "None",
        BotPendingAction::Restart => "Restart",
        BotPendingAction::Stop => "Stop",
        BotPendingAction::Update => "Update",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::TimeZone;

    pub fn info() -> ModApiServerInfo {
        ModApiServerInfo {
            mod_list: [
                "2886779102",
                r"D:\Steam\steamapps\workshop\content\440900\880454836\Mod.pak",
                r"C:\MyMods\Local.pak",
                "1159180273",
                "2886779102",
                "  ",
            ]
            .map(String::from)
            .to_vec(),
            server_name: "Schatten und Licht".into(),
            port: 7777,
            password: "geheim".into(),
        }
    }

    pub fn status() -> BotServerStatus {
        let mut status = BotServerStatus::new(
            0,
            "Schatten und Licht",
            BotServerState::Online,
            12,
            40,
            Some(Utc.with_ymd_and_hms(2026, 11, 30, 17, 0, 0).unwrap()),
            BotPendingAction::Restart,
            Some(Utc.with_ymd_and_hms(2026, 11, 30, 22, 0, 0).unwrap()),
            None,
        );
        status.countdown = true;
        status
    }

    pub fn versions() -> Vec<BotModVersion> {
        let version = |id, title: &str, time_updated, needs_update| BotModVersion {
            id,
            title: title.into(),
            time_updated,
            content_id: 1,
            preview_url: if id == 2_886_779_102 {
                "https://images.steamusercontent.com/ugc/1/A/".into()
            } else {
                "http://example.com/p.png".into()
            },
            needs_update,
        };
        vec![
            version(1_159_180_273, "Second\nmod", 1_764_500_001, true),
            version(2_886_779_102, "First", 1_764_500_000, false),
            version(999, "Not in the list", 1, false),
        ]
    }

    #[test]
    fn the_payload_follows_the_contract() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 18, 0, 0).unwrap();
        let (info, status, versions) = (info(), status(), versions());
        let input = BuildInput {
            server_id: "sul",
            info: &info,
            status_name: Some(&status.name),
            address: "54.38.92.192",
            send_password: false,
            versions: Some(&versions),
            status: Some(&status),
            now,
        };
        let payload = build(&input).unwrap();
        assert_eq!(payload.modlist, ["2886779102", "880454836", "1159180273"], "server order, paths become IDs");
        assert_eq!(payload.local_mods, 1, "a local pak is counted, not sent");
        assert_eq!(payload.connection.password, "", "the password stays home without the option");
        assert_eq!(build(&BuildInput { send_password: true, ..input }).unwrap().connection.password, "geheim");
        let ids: Vec<&str> = payload.mods.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["2886779102", "1159180273"], "versions only of the list, in its order");
        assert!(payload.mods[1].needs_update && payload.mods[1].title == "Second mod", "titles cleaned");
        assert!(payload.status.state == "Online" && payload.status.pending == "Restart" && payload.status.countdown);
        assert_eq!(payload.status.started_utc.as_deref(), Some("2026-11-30T17:00:00Z"));
        assert_eq!(payload.status.pending_at_utc.as_deref(), Some("2026-11-30T22:00:00Z"));
        assert!(payload.status.paused_until_utc.is_none() && payload.sent_utc == "2026-11-30T18:00:00Z");

        let json = payload.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["Version"], 1);
        assert_eq!(value["Server"], "sul");
        assert_eq!(value["Connection"]["IpAddress"], "54.38.92.192");
        assert_eq!(value["Connection"]["Port"], 7777);
        assert!(value["Modlist"][0].is_string() && value["Status"]["PausedUntilUtc"].is_null(), "{json}");
        assert_eq!(value["Mods"][0]["TimeUpdated"], 1_764_500_000);
        assert_eq!(value["Mods"][0]["Preview"], "https://images.steamusercontent.com/ugc/1/A/", "the workshop picture");
        assert_eq!(value["Mods"][1]["Preview"], "", "none over http: it stays empty");
        assert_eq!(value["LocalMods"], 1);
        assert!(!json.contains("MyMods") && !json.contains("steamapps") && !json.contains("geheim"), "{json}");

        let bare = ModApiServerInfo { server_name: String::new(), ..info.clone() };
        let stopped = build(&BuildInput {
            info: &bare,
            status_name: None,
            address: "not a host!",
            versions: None,
            status: None,
            ..input
        })
        .unwrap();
        assert!(stopped.status.state == "Stopped" && stopped.status.pending == "None" && stopped.mods.is_empty());
        assert!(stopped.name == "sul" && stopped.connection.ip_address.is_empty(), "name falls back to the ID");
        assert!(build(&BuildInput { server_id: "SUL", ..input }).is_none(), "an invalid server ID is refused");
    }
}
