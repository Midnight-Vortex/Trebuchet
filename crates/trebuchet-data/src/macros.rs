//! Message macros of the Funcom Dedicated Server Launcher, `{servername}`, `{reason}`, `{ip}` ... (port of
//! `TrebuchetLib/ServerMacros.cs`).

use crate::dotnet::datetime::format_full_short;
use crate::server_profile::ServerProfile;
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use regex::{Captures, Regex};
use std::sync::LazyLock;

/// The documented tokens (`ServerMacros.Tokens`).
pub const TOKENS: [&str; 21] = [
    "{servername}",
    "{reason}",
    "{ip}",
    "{game_port}",
    "{steam_port}",
    "{rcon_port}",
    "{server_password}",
    "{admin_password}",
    "{rcon_password}",
    "{trebuchet_version}",
    "{dsl_version}",
    "{server_revision}",
    "{branch_name}",
    "{server_pid}",
    "{map_name}",
    "{date_now_iso}",
    "{date_now_human}",
    "{engine_version}",
    "{players}",
    "{max_players}",
    "{instance}",
];

/// What the macros need of a running server (`IConanServerProcess` and its `Infos`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MacroProcess {
    /// `Infos.Title`: the server name it was started with.
    pub title: String,
    /// `Infos.Port`: the game port.
    pub port: i32,
    /// `Infos.QueryPort`.
    pub query_port: i32,
    /// `Infos.RConPort`.
    pub rcon_port: i32,
    /// `Infos.RConPassword`.
    pub rcon_password: String,
    /// `PId`.
    pub pid: i32,
    /// `Players`.
    pub players: i32,
    /// `MaxPlayers` (0 when not known yet).
    pub max_players: i32,
}

/// Port of `MacroContext`: the values available to the macros, plus what C# took from the environment (the version,
/// the clock and the culture), so the expansion is a pure function.
#[derive(Debug, Clone)]
pub struct MacroContext<'a> {
    /// `Profile`: the server save.
    pub profile: Option<&'a ServerProfile>,
    /// `Process`: the running server.
    pub process: Option<&'a MacroProcess>,
    /// `Instance`.
    pub instance: i32,
    /// `Reason`.
    pub reason: String,
    /// `ExternalIp`.
    pub external_ip: String,
    /// `EngineVersion` ("UE4" or "UE5").
    pub engine_version: String,
    /// `BranchName` (the display name of the edition).
    pub branch_name: String,
    /// `ServerRevision` (the build ID).
    pub server_revision: String,
    /// `MapName`; empty: the last segment of the map of the save.
    pub map_name: String,
    /// `Extra`: more tokens (`{count}`, `{minutes}`, `{old_ip}` ...), names without case; a later entry wins.
    pub extra: Vec<(String, String)>,
    /// The version of Trebuchet with three parts (`Assembly.GetEntryAssembly().GetName().Version.ToString(3)`).
    pub app_version: String,
    /// `DateTime.UtcNow` for `{date_now_iso}`.
    pub now_utc: DateTime<Utc>,
    /// `DateTime.Now` for `{date_now_human}`.
    pub now_local: NaiveDateTime,
    /// `CultureInfo.CurrentCulture` name for `{date_now_human}` (format "f"), e.g. "de-DE".
    pub culture: String,
}

impl Default for MacroContext<'_> {
    /// An empty context with the current time, the version of this crate and the culture "en-US".
    fn default() -> Self {
        MacroContext {
            profile: None,
            process: None,
            instance: 0,
            reason: String::new(),
            external_ip: String::new(),
            engine_version: String::new(),
            branch_name: String::new(),
            server_revision: String::new(),
            map_name: String::new(),
            extra: Vec::new(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            now_utc: Utc::now(),
            now_local: Local::now().naive_local(),
            culture: "en-US".to_string(),
        }
    }
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([A-Za-z_]+)\}").expect("valid regex"));

/// `ServerMacros.GetConnectAddress`: the external IP, else the MultiHome address of the save, else 127.0.0.1.
fn connect_address(context: &MacroContext) -> String {
    if !context.external_ip.trim().is_empty() {
        return context.external_ip.clone();
    }
    if let Some(profile) = context.profile.filter(|p| p.enable_multi_home && !p.multi_home_address.trim().is_empty()) {
        return profile.multi_home_address.trim().to_string();
    }
    "127.0.0.1".to_string()
}

/// `ServerMacros.GetMapName`: the last segment of the map path.
fn map_name_of(map_path: Option<&str>) -> String {
    let Some(path) = map_path.filter(|p| !p.trim().is_empty()) else { return String::new() };
    let name = path.trim().trim_end_matches('/');
    match name.rfind('/') {
        Some(index) => name[index + 1..].to_string(),
        None => name.to_string(),
    }
}

/// `Utils.BuildConnectionInfo`: name, address, query address, password (when the save has one) and version, lines
/// joined with the platform line break.
pub fn connection_info(context: &MacroContext) -> String {
    let mut lines = vec![
        format!("Name: {}", expand("{servername}", context)),
        format!("IP: {}", expand("{ip}:{game_port}", context)),
        format!("Query: {}", expand("{ip}:{steam_port}", context)),
    ];
    if let Some(password) = context.profile.map(|p| &p.server_password).filter(|p| !p.is_empty()) {
        lines.push(format!("Password: {password}"));
    }
    lines.push(expand("Version: {server_revision} ({engine_version}, {branch_name})", context));
    lines.join(if cfg!(windows) { "\r\n" } else { "\n" })
}

/// `ServerMacros.BuildValues`: every token (lower case, without braces) with its value.
fn build_values(context: &MacroContext) -> Vec<(String, String)> {
    let profile = context.profile;
    let process = context.process;
    let server_name =
        profile.map(|p| p.server_name.clone()).or_else(|| process.map(|p| p.title.clone())).unwrap_or_default();
    let game_port = profile
        .map(|p| p.game_client_port)
        .or_else(|| process.map(|p| p.port))
        .unwrap_or(ServerProfile::GAME_CLIENT_PORT_DEFAULT)
        .to_string();
    let address = connect_address(context);
    let max_players = match process {
        Some(p) if p.max_players > 0 => p.max_players,
        _ => profile.map_or(0, |p| p.max_players),
    };
    let mut values = vec![
        ("servername", server_name),
        // steam://connect links were removed. Texts saved with the old tokens get the plain address.
        ("steamconnect", format!("{address}:{game_port}")),
        ("steamconnect_nopassword", format!("{address}:{game_port}")),
        ("reason", context.reason.clone()),
        ("ip", address),
        ("game_port", game_port),
        (
            "steam_port",
            profile
                .map(|p| p.source_query_port)
                .or_else(|| process.map(|p| p.query_port))
                .unwrap_or(ServerProfile::SOURCE_QUERY_PORT_DEFAULT)
                .to_string(),
        ),
        (
            "rcon_port",
            profile
                .map(|p| p.rcon_port)
                .or_else(|| process.map(|p| p.rcon_port))
                .unwrap_or(ServerProfile::RCON_PORT_DEFAULT)
                .to_string(),
        ),
        ("server_password", profile.map(|p| p.server_password.clone()).unwrap_or_default()),
        ("admin_password", profile.map(|p| p.admin_password.clone()).unwrap_or_default()),
        (
            "rcon_password",
            profile
                .map(|p| p.rcon_password.clone())
                .or_else(|| process.map(|p| p.rcon_password.clone()))
                .unwrap_or_default(),
        ),
        ("trebuchet_version", context.app_version.clone()),
        ("dsl_version", context.app_version.clone()),
        ("server_revision", context.server_revision.clone()),
        ("server_snapshot", context.server_revision.clone()),
        ("branch_name", context.branch_name.clone()),
        ("server_pid", process.map(|p| p.pid.to_string()).unwrap_or_default()),
        (
            "map_name",
            if context.map_name.is_empty() {
                map_name_of(profile.map(|p| p.map.as_str()))
            } else {
                context.map_name.clone()
            },
        ),
        ("date_now_iso", context.now_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
        ("date_now_human", format_full_short(&context.now_local, &context.culture)),
        ("engine_version", context.engine_version.clone()),
        ("players", process.map_or_else(|| "0".to_string(), |p| p.players.to_string())),
        ("max_players", max_players.to_string()),
        ("instance", context.instance.to_string()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect::<Vec<_>>();
    for (key, value) in &context.extra {
        let key = key.to_lowercase();
        match values.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) => entry.1 = value.clone(),
            None => values.push((key, value.clone())),
        }
    }
    values
}

/// Port of `ServerMacros.Expand`: replaces every `{token}` (letters and `_`, any case) with its value; unknown tokens
/// stay as they are. A text without `{` is returned unchanged.
pub fn expand(template: &str, context: &MacroContext) -> String {
    if template.is_empty() || !template.contains('{') {
        return template.to_string();
    }
    let values = build_values(context);
    TOKEN
        .replace_all(template, |captures: &Captures| {
            let name = captures[1].to_lowercase();
            match values.iter().find(|(key, _)| *key == name) {
                Some((_, value)) => value.clone(),
                None => captures[0].to_string(),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn context<'a>(profile: Option<&'a ServerProfile>, process: Option<&'a MacroProcess>) -> MacroContext<'a> {
        MacroContext {
            profile,
            process,
            instance: 2,
            reason: "Mod update".into(),
            engine_version: "UE5".into(),
            branch_name: "Enhanced".into(),
            server_revision: "12345".into(),
            app_version: "0.9.39".into(),
            now_utc: DateTime::parse_from_rfc3339("2026-11-30T15:04:05.678Z").unwrap().with_timezone(&Utc),
            now_local: NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(16, 4, 5).unwrap(),
            culture: "de-DE".into(),
            ..MacroContext::default()
        }
    }

    #[test]
    fn expands_every_token() {
        let profile = ServerProfile {
            server_name: "Exiles".into(),
            server_password: "pw".into(),
            admin_password: "admin".into(),
            rcon_password: "rcon".into(),
            map: "/Game/DLC_EXT/DLC_Siptah/Maps/DLC_Isle_of_Siptah/".into(),
            max_players: 40,
            ..Default::default()
        };
        let process = MacroProcess { pid: 4242, players: 3, max_players: 0, ..Default::default() };
        let mut ctx = context(Some(&profile), Some(&process));
        ctx.extra = vec![("Minutes".into(), "15".into()), ("old_ip".into(), "1.1.1.1".into())];
        let text = "{SERVERNAME}|{reason}|{Reason}|{ip}|{game_port}|{steam_port}|{rcon_port}|{server_password}|{admin_password}|{rcon_password}|{trebuchet_version}|{dsl_version}|{server_revision}|{server_snapshot}|{branch_name}|{server_pid}|{map_name}|{date_now_iso}|{date_now_human}|{engine_version}|{players}|{max_players}|{instance}|{minutes}|{old_ip}|{steamconnect}|{unknown}|{x1}";
        assert_eq!(
            expand(text, &ctx),
            "Exiles|Mod update|Mod update|127.0.0.1|7777|27015|25575|pw|admin|rcon|0.9.39|0.9.39|12345|12345|Enhanced|4242|DLC_Isle_of_Siptah|2026-11-30T15:04:05Z|Montag, 30. November 2026 16:04|UE5|3|40|2|15|1.1.1.1|127.0.0.1:7777|{unknown}|{x1}"
        );
    }

    #[test]
    fn falls_back_to_the_process_and_defaults() {
        let process = MacroProcess {
            title: "Running".into(),
            port: 7779,
            query_port: 27017,
            rcon_port: 25577,
            rcon_password: "p".into(),
            pid: 1,
            players: 0,
            max_players: 20,
        };
        let ctx = MacroContext { external_ip: "5.6.7.8".into(), ..context(None, Some(&process)) };
        assert_eq!(
            expand(
                "{servername} {ip}:{game_port} {steam_port} {rcon_port} {rcon_password} {max_players} {map_name}",
                &ctx
            ),
            "Running 5.6.7.8:7779 27017 25577 p 20 "
        );
        let empty = context(None, None);
        assert_eq!(expand("{servername}|{game_port}|{players}|{server_pid}|{max_players}", &empty), "|7777|0||0");
        let multi_home =
            ServerProfile { enable_multi_home: true, multi_home_address: " 10.0.0.5 ".into(), ..Default::default() };
        assert_eq!(expand("{ip}", &context(Some(&multi_home), None)), "10.0.0.5");
        assert_eq!(expand("no tokens", &empty), "no tokens");
        assert_eq!(expand("", &empty), "");
    }
}
