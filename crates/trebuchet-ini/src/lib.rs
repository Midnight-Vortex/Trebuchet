//! INI files of the game and the server, written as Trebuchet does (port of YuuIni, IniSettingAttribute,
//! ConsoleHotkeySettings).
//!
//! * [`document`]: an INI document that parses and writes like the NuGet package Yuu.Ini 0.2.0 with Trebuchet's
//!   configuration and `IniDocumentExtensions` (`Key = Value` lines, `\n` endings, `[]` tolerated, duplicate sections
//!   merged before writing).
//! * [`client`]: the edits of every client launch (`YuuIniClientFiles`) and the auto-connect entry.
//! * [`server`]: the edits of every server start (`YuuIniServerFiles`).
//! * [`server_infos`]: name, ports and RCon of a running server read back from its INIs (`GetInfosFromIni`).
//! * [`console_hotkey`]: the console key in Input.ini, edited as text (`ConsoleHotkeySettings`).
//! * [`editor`]: the INI tabs of the server console (load, save with `.bak`).
//! * [`text`]: encodings and the atomic file write of the C# file layer (`Tools.GetFileContent`/`SetFileContent`).
//!
//! Paths come in resolved: following the junction chain behind `ConanSandbox\Saved` is the job of the OS layer.
//! All functions are synchronous; the files are small.

pub mod client;
pub mod console_hotkey;
pub mod document;
pub mod dotnet;
pub mod editor;
pub mod error;
pub mod log_filters;
pub mod server;
pub mod server_infos;
pub mod text;

pub use client::{
    ClientConnection, ClientIniFile, ClientIniPaths, ClientIniSettings, write_client_ini, write_last_connection,
};
pub use document::{IniDocument, IniNode, IniParameter, IniSection};
pub use error::IniError;
pub use server::{ServerIniFile, ServerIniPaths, ServerIniSettings, VoiceChatMode, server_ini_path, write_server_ini};
pub use server_infos::{ServerInfos, read_server_infos};
pub use text::TextEncoding;
