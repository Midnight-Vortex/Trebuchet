//! Settings, profiles, mod lists, sequences and the files they live in (port of the data model of TrebuchetLib).
//!
//! The Rust port reads and writes the files of the C# app 0.9.39 without loss: the same JSON property names,
//! defaults, file names and folder layout. Network, processes, INI files and the GUI live in other crates.

pub mod client_profile;
pub mod config;
pub mod dotnet;
pub mod json;
pub mod log_filters;
pub mod modlist;
pub mod sequence;
pub mod server_profile;
pub mod text;
pub mod ui_config;

pub use client_profile::{ClientConnection, ClientProfile};
pub use config::Config;
pub use dotnet::TimeSpan;
pub use modlist::{ModListProfile, ModlistExport};
pub use sequence::{Sequence, SequenceAction};
pub use server_profile::{RestartWarning, ServerProfile};
pub use ui_config::UiConfig;
