//! Steam content of Trebuchet: workshop mods and dedicated server files.
//!
//! Two interchangeable backends download the content:
//!
//! * [`BackendKind::Steamroom`] (primary, default): the Rust crate `steamroom`, inside the process.
//! * [`BackendKind::DepotDownloader`] (secondary): an external DepotDownloader executable.
//!
//! [`ContentDownloader`] runs the selected backend and, when the fallback is on, the other one
//! if the first fails. Both write the same layout as the C# Trebuchet (see [`layout`]) and record
//! the installed manifests in the same `depot.config` (see [`depot_config`]), so a switch never
//! needs a new download, and the C# and the Rust version can share one data directory.

pub mod backend;
pub mod depot_config;
pub mod depotdownloader;
pub mod downloader;
pub mod layout;
pub mod steamroom_backend;

pub use backend::{
    AppInstall, AppRequest, BackendError, BackendKind, BackendSettings, ContentBackend, JobContext, ProgressEvent,
    UgcInstall, WorkshopItem,
};
pub use depot_config::{DepotConfigStore, UgcStatus};
pub use downloader::{ContentDownloader, ItemOutcome};
pub use layout::WorkshopLayout;
