//! Sequences of a server save: what runs when it starts or stops (port of the data model of
//! `TrebuchetLib/Sequences/*`; the runner belongs to the launcher).
//!
//! JSON: `{ "Actions": [ { "ActionType": "<discriminator>", ... } ] }`. System.Text.Json expects the discriminator as
//! the first property; it is always written first. Reading accepts it anywhere. An unknown discriminator is an error
//! (well formed JSON of a newer version: the save is left untouched).

use crate::dotnet::TimeSpan;
use crate::json::null_as_default;
use serde::{Deserialize, Serialize};

/// Port of `Sequence`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sequence {
    /// `Actions`, run in order.
    #[serde(rename = "Actions", deserialize_with = "null_as_default")]
    pub actions: Vec<SequenceAction>,
}

/// One step of a sequence (port of `ISequenceAction` and its `[JsonDerivedType]` list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ActionType")]
pub enum SequenceAction {
    /// `SequenceActionBackupServerData` ("BackupServer").
    #[serde(rename = "BackupServer")]
    BackupServer(BackupServerAction),
    /// `SequenceActionBroadcast` ("Broadcast").
    #[serde(rename = "Broadcast")]
    Broadcast(BroadcastAction),
    /// `SequenceActionDiscordWebHook` ("DiscordWebhook").
    #[serde(rename = "DiscordWebhook")]
    DiscordWebhook(DiscordWebhookAction),
    /// `SequenceActionExecuteProcess` ("ExecuteProcess").
    #[serde(rename = "ExecuteProcess")]
    ExecuteProcess(ExecuteProcessAction),
    /// `SequenceActionRConCommand` ("RConCommand").
    #[serde(rename = "RConCommand")]
    RConCommand(RConCommandAction),
    /// `SequenceActionSendRESTQuery` ("RestRequest").
    #[serde(rename = "RestRequest")]
    RestRequest(RestRequestAction),
    /// `SequenceActionWait` ("Wait").
    #[serde(rename = "Wait")]
    Wait(WaitAction),
    /// `SequenceActionWaitOffline` ("WaitOffline").
    #[serde(rename = "WaitOffline")]
    WaitOffline(WaitOfflineAction),
    /// `SequenceActionWaitOnline` ("WaitOnline").
    #[serde(rename = "WaitOnline")]
    WaitOnline(WaitOnlineAction),
    /// `SequenceMainAction` ("MainAction"): the start, stop or restart itself.
    #[serde(rename = "MainAction")]
    MainAction(MainAction),
}

impl SequenceAction {
    /// Every discriminator, in the order of the `[JsonDerivedType]` attributes.
    pub const DISCRIMINATORS: [&'static str; 10] = [
        "BackupServer",
        "Broadcast",
        "DiscordWebhook",
        "ExecuteProcess",
        "RConCommand",
        "RestRequest",
        "Wait",
        "WaitOffline",
        "WaitOnline",
        "MainAction",
    ];

    /// The `ActionType` of this action.
    pub fn discriminator(&self) -> &'static str {
        match self {
            SequenceAction::BackupServer(_) => "BackupServer",
            SequenceAction::Broadcast(_) => "Broadcast",
            SequenceAction::DiscordWebhook(_) => "DiscordWebhook",
            SequenceAction::ExecuteProcess(_) => "ExecuteProcess",
            SequenceAction::RConCommand(_) => "RConCommand",
            SequenceAction::RestRequest(_) => "RestRequest",
            SequenceAction::Wait(_) => "Wait",
            SequenceAction::WaitOffline(_) => "WaitOffline",
            SequenceAction::WaitOnline(_) => "WaitOnline",
            SequenceAction::MainAction(_) => "MainAction",
        }
    }

    /// A new action of this type with its defaults (what the sequence editor adds), `None` for an unknown one.
    pub fn new_default(discriminator: &str) -> Option<SequenceAction> {
        Some(match discriminator {
            "BackupServer" => SequenceAction::BackupServer(Default::default()),
            "Broadcast" => SequenceAction::Broadcast(Default::default()),
            "DiscordWebhook" => SequenceAction::DiscordWebhook(Default::default()),
            "ExecuteProcess" => SequenceAction::ExecuteProcess(Default::default()),
            "RConCommand" => SequenceAction::RConCommand(Default::default()),
            "RestRequest" => SequenceAction::RestRequest(Default::default()),
            "Wait" => SequenceAction::Wait(Default::default()),
            "WaitOffline" => SequenceAction::WaitOffline(Default::default()),
            "WaitOnline" => SequenceAction::WaitOnline(Default::default()),
            "MainAction" => SequenceAction::MainAction(Default::default()),
            _ => return None,
        })
    }
}

/// Port of `SequenceMainAction` (no fields).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MainAction {}

/// Port of `SequenceActionBackupServerData`: zip backup of the save; refused while the server process runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupServerAction {
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
    /// `MaxAge`, default 7 days.
    #[serde(rename = "MaxAge")]
    pub max_age: TimeSpan,
}

impl Default for BackupServerAction {
    fn default() -> Self {
        BackupServerAction { cancel_on_failure: false, max_age: TimeSpan::from_days(7) }
    }
}

/// Port of `SequenceActionBroadcast`: message to the players over RCon and/or Discord.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BroadcastAction {
    /// `Message` (macros are expanded).
    #[serde(rename = "Message", deserialize_with = "null_as_default")]
    pub message: String,
    /// `SendRCon`, default true.
    #[serde(rename = "SendRCon")]
    pub send_rcon: bool,
    /// `SendDiscord`, default true.
    #[serde(rename = "SendDiscord")]
    pub send_discord: bool,
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
}

impl Default for BroadcastAction {
    fn default() -> Self {
        BroadcastAction { message: String::new(), send_rcon: true, send_discord: true, cancel_on_failure: false }
    }
}

/// Port of `SequenceActionDiscordWebHook`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordWebhookAction {
    /// `Message` (macros are expanded).
    #[serde(rename = "Message", deserialize_with = "null_as_default")]
    pub message: String,
    /// `DiscordWebHook`, default [`DiscordWebhookAction::PLACEHOLDER`].
    #[serde(rename = "DiscordWebHook", deserialize_with = "null_as_default")]
    pub discord_web_hook: String,
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
}

impl DiscordWebhookAction {
    /// Default webhook of a new action: deliberately invalid ("hhttps"), so it is never called.
    pub const PLACEHOLDER: &'static str = "hhttps://discord.com/api/webhooks/...";
}

impl Default for DiscordWebhookAction {
    fn default() -> Self {
        DiscordWebhookAction {
            message: String::new(),
            discord_web_hook: Self::PLACEHOLDER.into(),
            cancel_on_failure: false,
        }
    }
}

/// Port of `SequenceActionExecuteProcess`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExecuteProcessAction {
    /// `Filename`.
    #[serde(rename = "Filename", deserialize_with = "null_as_default")]
    pub filename: String,
    /// `Arguments` (macros are expanded).
    #[serde(rename = "Arguments", deserialize_with = "null_as_default")]
    pub arguments: String,
    /// `WaitForProcessToExit` (at most [`ExecuteProcessAction::MAX_WAIT`]).
    #[serde(rename = "WaitForProcessToExit")]
    pub wait_for_process_to_exit: bool,
    /// `CancelIfExitCodeIsError`.
    #[serde(rename = "CancelIfExitCodeIsError")]
    pub cancel_if_exit_code_is_error: bool,
    /// `CreateNoWindow`.
    #[serde(rename = "CreateNoWindow")]
    pub create_no_window: bool,
    /// `UseShellExecute`.
    #[serde(rename = "UseShellExecute")]
    pub use_shell_execute: bool,
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
}

impl ExecuteProcessAction {
    /// `MaxWait`: a process still running after an hour is ended with its process tree.
    pub const MAX_WAIT: TimeSpan = TimeSpan::from_hours(1);
}

/// Port of `SequenceActionRConCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RConCommandAction {
    /// `RConCommand` (macros are expanded).
    #[serde(rename = "RConCommand", deserialize_with = "null_as_default")]
    pub rcon_command: String,
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
}

/// HTTP methods of [`RestRequestAction::http_method`] (`SequenceActionSendRESTQuery.GetMethod`).
pub const REST_HTTP_METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "TRACE", "DELETE"];

/// Port of `SequenceActionSendRESTQuery`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RestRequestAction {
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
    /// `Url`.
    #[serde(rename = "Url", deserialize_with = "null_as_default")]
    pub url: String,
    /// `HttpMethod`: index into [`REST_HTTP_METHODS`]; any other value is GET.
    #[serde(rename = "HttpMethod")]
    pub http_method: i32,
    /// `Body` (macros are expanded).
    #[serde(rename = "Body", deserialize_with = "null_as_default")]
    pub body: String,
    /// `Headers`: one `Name:Value` per line, default `Content-Type:application/json`.
    #[serde(rename = "Headers", deserialize_with = "null_as_default")]
    pub headers: String,
    /// `TimeOut`, default 10 s (see [`RestRequestAction::effective_timeout`]).
    #[serde(rename = "TimeOut")]
    pub time_out: TimeSpan,
}

impl Default for RestRequestAction {
    fn default() -> Self {
        RestRequestAction {
            cancel_on_failure: false,
            url: String::new(),
            http_method: 0,
            body: String::new(),
            headers: "Content-Type:application/json".into(),
            time_out: TimeSpan::from_seconds(10),
        }
    }
}

impl RestRequestAction {
    /// `MaxTimeOut`: 5 minutes.
    pub const MAX_TIME_OUT: TimeSpan = TimeSpan::from_minutes(5);

    /// The HTTP method (`GetMethod`): GET for 0 and every unknown value.
    pub fn method(&self) -> &'static str {
        usize::try_from(self.http_method).ok().and_then(|i| REST_HTTP_METHODS.get(i)).copied().unwrap_or("GET")
    }

    /// The timeout used: a zero, negative or too long one (an infinite one in a save) becomes 5 minutes.
    pub fn effective_timeout(&self) -> TimeSpan {
        if self.time_out <= TimeSpan::ZERO || self.time_out > Self::MAX_TIME_OUT {
            Self::MAX_TIME_OUT
        } else {
            self.time_out
        }
    }

    /// Port of `ParseHeaders`: one header per line (`Environment.NewLine`), name and value split at the first colon
    /// and trimmed; lines without colon, name or value are skipped. Values are not expanded yet.
    pub fn parsed_headers(&self) -> Vec<(String, String)> {
        parse_rest_headers(&self.headers)
    }
}

/// Port of `SequenceActionSendRESTQuery.ParseHeaders` (see [`RestRequestAction::parsed_headers`]). Lines are split at
/// `\n` with a `\r` before it removed, so headers typed on any platform are read.
pub fn parse_rest_headers(headers: &str) -> Vec<(String, String)> {
    headers
        .split('\n')
        .filter_map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let (key, value) = line.split_once(':')?;
            let (key, value) = (key.trim(), value.trim());
            (!key.is_empty() && !value.is_empty()).then(|| (key.to_string(), value.to_string()))
        })
        .collect()
}

/// Port of `SequenceActionWait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitAction {
    /// `WaitTime`, default 5 minutes.
    #[serde(rename = "WaitTime")]
    pub wait_time: TimeSpan,
    /// `SkipIfNoPlayers`: stop waiting once the server is online with nobody connected.
    #[serde(rename = "SkipIfNoPlayers")]
    pub skip_if_no_players: bool,
}

impl Default for WaitAction {
    fn default() -> Self {
        WaitAction { wait_time: TimeSpan::from_minutes(5), skip_if_no_players: false }
    }
}

/// Port of `SequenceActionWaitOffline`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitOfflineAction {
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
    /// `TimeOut`, default 5 minutes.
    #[serde(rename = "TimeOut")]
    pub time_out: TimeSpan,
}

impl Default for WaitOfflineAction {
    fn default() -> Self {
        WaitOfflineAction { cancel_on_failure: false, time_out: TimeSpan::from_minutes(5) }
    }
}

/// Port of `SequenceActionWaitOnline`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaitOnlineAction {
    /// `CancelOnFailure`.
    #[serde(rename = "CancelOnFailure")]
    pub cancel_on_failure: bool,
    /// `TimeOut`, default 10 minutes.
    #[serde(rename = "TimeOut")]
    pub time_out: TimeSpan,
}

impl Default for WaitOnlineAction {
    fn default() -> Self {
        WaitOnlineAction { cancel_on_failure: false, time_out: TimeSpan::from_minutes(10) }
    }
}

/// Port of `SequenceArgs.Expand`: the macro expander of the instance (if any), then `{Reason}` (exactly this
/// spelling) is replaced by the reason.
pub fn expand_sequence_text(text: &str, reason: &str, expander: Option<&dyn Fn(&str) -> String>) -> String {
    let expanded = expander.map_or_else(|| text.to_string(), |expand| expand(text));
    expanded.replace("{Reason}", reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_compact};

    #[test]
    fn discriminator_is_written_first() {
        let sequence = Sequence {
            actions: vec![
                SequenceAction::MainAction(MainAction {}),
                SequenceAction::WaitOnline(WaitOnlineAction::default()),
                SequenceAction::Wait(WaitAction::default()),
            ],
        };
        assert_eq!(
            to_string_compact(&sequence).unwrap(),
            r#"{"Actions":[{"ActionType":"MainAction"},{"ActionType":"WaitOnline","CancelOnFailure":false,"TimeOut":"00:10:00"},{"ActionType":"Wait","WaitTime":"00:05:00","SkipIfNoPlayers":false}]}"#
        );
    }

    #[test]
    fn every_action_round_trips_with_its_defaults() {
        for name in SequenceAction::DISCRIMINATORS {
            let action = SequenceAction::new_default(name).unwrap();
            assert_eq!(action.discriminator(), name);
            let json = to_string_compact(&action).unwrap();
            assert!(json.starts_with(&format!("{{\"ActionType\":\"{name}\"")), "{json}");
            assert_eq!(from_json_str::<SequenceAction>(&json).unwrap(), action);
            let minimal: SequenceAction = from_json_str(&format!("{{\"ActionType\":\"{name}\"}}")).unwrap();
            assert_eq!(minimal, action, "missing fields take the C# defaults");
        }
        assert!(SequenceAction::new_default("RestartCountdown").is_none());
    }

    #[test]
    fn reading_rules() {
        let json = r#"{"Actions":[{"Message":"hi","ActionType":"Broadcast","Unknown":1},{"ActionType":"RestRequest","HttpMethod":9,"TimeOut":"00:00:00"}]}"#;
        let sequence: Sequence = from_json_str(json).unwrap();
        let SequenceAction::Broadcast(broadcast) = &sequence.actions[0] else { panic!() };
        assert_eq!(broadcast.message, "hi");
        assert!(broadcast.send_rcon && broadcast.send_discord);
        let SequenceAction::RestRequest(rest) = &sequence.actions[1] else { panic!() };
        assert_eq!(rest.method(), "GET");
        assert_eq!(rest.effective_timeout(), TimeSpan::from_minutes(5));
        assert!(from_json_str::<Sequence>(r#"{"Actions":[{"ActionType":"Teleport"}]}"#).is_err());
        assert!(from_json_str::<Sequence>(r#"{"Actions":[{"WaitTime":"00:01:00"}]}"#).is_err());
        assert_eq!(from_json_str::<Sequence>(r#"{"Actions":null}"#).unwrap(), Sequence::default());
    }

    #[test]
    fn rest_headers() {
        let headers = "Content-Type:application/json\r\nAuthorization: Bearer a:b\n:x\nNoColon\nEmpty: \n";
        assert_eq!(
            parse_rest_headers(headers),
            [
                ("Content-Type".to_string(), "application/json".to_string()),
                ("Authorization".to_string(), "Bearer a:b".to_string())
            ]
        );
        let rest = RestRequestAction { http_method: 5, time_out: TimeSpan::from_seconds(30), ..Default::default() };
        assert_eq!(rest.method(), "DELETE");
        assert_eq!(rest.effective_timeout(), TimeSpan::from_seconds(30));
    }

    #[test]
    fn expand_replaces_reason_after_the_macros() {
        let upper = |text: &str| text.replace("{servername}", "Exiles");
        assert_eq!(
            expand_sequence_text("{servername}: {Reason} {reason}", "Update", Some(&upper)),
            "Exiles: Update {reason}"
        );
        assert_eq!(expand_sequence_text("{Reason}", "Mods", None), "Mods");
    }
}
