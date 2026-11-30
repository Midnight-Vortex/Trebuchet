//! Network parts of Trebuchet: RCon, Source query, game log reader, console line rules, Discord webhooks, REST
//! requests, external IP and the network helpers of the server settings.
//!
//! Port of the network code of `TrebuchetLib` (C# branch `master`, 0.9.39):
//!
//! | C#                                                        | Rust                     |
//! |-----------------------------------------------------------|--------------------------|
//! | `Rcon.cs`, `IRcon.cs`, `RConResponse.cs`, `RconPacketType.cs`, `RConTestResult.cs` | [`rcon`] |
//! | `SourceQueryReader.cs`                                    | [`source_query`]         |
//! | `LogReader.cs`                                            | [`log_reader`]           |
//! | `ConsoleLogSource.cs`, line rules of `MixedConsoleViewModel.cs` | [`console`]        |
//! | `DiscordWebHooks.cs`, `UserDefinedNotifications.cs`, `SequenceActionDiscordWebHook.cs` | [`webhook`] |
//! | `Sequences/SequenceActionSendRESTQuery.cs`                | [`rest`]                 |
//! | `Services/ExternalIpProvider.cs`                          | [`external_ip`]          |
//! | `Services/NetworkTools.cs`, `Utils.BuildConnectionInfo`   | [`network_tools`]        |
//!
//! Texts that the C# code expands with macros (messages, user names, REST bodies and headers) are taken here already
//! expanded. Background work (query polling, log tailing, keep-alive timers) runs on tokio.

pub mod console;
pub mod external_ip;
pub mod log_reader;
pub mod network_tools;
pub mod rcon;
pub mod rest;
pub mod source_query;
pub mod webhook;

mod http_body;
mod text;
mod time_fmt;

#[cfg(test)]
mod test_http;

pub use console::{
    ConsoleLogSource, PlayerLine, PlayerSyncSchedule, PlayerTracker, ServerLineRoute, TrackOutcome,
    classify_player_line, parse_list_players, route_log_line, route_server_line,
};
pub use external_ip::ExternalIpProvider;
pub use log_reader::{GameLogLine, LogLevel, LogLineSink, LogReader, LogStartMode, ParsedLogLine, try_parse_line};
pub use network_tools::{
    ConnectionInfo, NetworkAdapterInfo, PortProtocol, PortTestResult, ServerPortKind, ServerPortTest,
    connection_info_text, local_adapters, test_port, test_server_ports,
};
pub use rcon::{Rcon, RconError, RconLogEntry, RconLogSink, RconPacketType, RconResponse, RconTestResult};
pub use rest::{RestError, RestExecutor, RestMethod, RestRequest};
pub use source_query::{SourceQueryInfo, SourceQueryReader};
pub use webhook::{DiscordWebhookClient, WebhookError, WebhookNotifyError};
