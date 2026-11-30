//! Settings, profiles, mod lists, sequences and the files they live in (port of the data model of TrebuchetLib).
//!
//! The Rust port reads and writes the files of the C# app 0.9.39 without loss: the same JSON property names, defaults,
//! file names and folder layout. Network, processes, INI files and the GUI live in other crates.
//!
//! - [`json`]: how every file is written and read, atomic saves, repair of damaged files.
//! - Models: [`Config`], [`UiConfig`], [`ClientProfile`], [`ServerProfile`], [`ModListProfile`],
//!   [`sync::SyncProfile`], [`Sequence`], [`start_dates`], [`crash_restarts`], [`maps`].
//! - [`files`]: folder layout per edition, profile stores (list, create, rename, ...), references between settings and
//!   profiles, name rules.
//! - Mod lists: [`modlist`] (IDs, mod paths), [`import`] (JSON/text import and export), [`mismatch`] (the server mod
//!   list of a mod mismatch in the client log), [`sync`] (sync URLs and remote sync lists).
//! - Texts: [`macros`] (message macros), [`localized`] (default texts per UI language), [`example_profile`].

pub mod client_profile;
pub mod config;
pub mod crash_restarts;
pub mod dotnet;
pub mod example_profile;
pub mod files;
pub mod import;
pub mod json;
pub mod limits;
pub mod localized;
pub mod log_filters;
pub mod macros;
pub mod maps;
pub mod mismatch;
pub mod modlist;
pub mod sequence;
pub mod server_profile;
pub mod start_dates;
pub mod sync;
pub mod text;
pub mod texts;
pub mod ui_config;

pub use client_profile::{ClientConnection, ClientProfile};
pub use config::Config;
pub use dotnet::TimeSpan;
pub use files::{AppFiles, AppPaths, ProfileKind, ProfileRef, ProfileStore};
pub use localized::UiLanguage;
pub use modlist::{ModListProfile, ModlistExport};
pub use sequence::{Sequence, SequenceAction};
pub use server_profile::{RestartWarning, ServerProfile};
pub use sync::SyncProfile;
pub use ui_config::UiConfig;
