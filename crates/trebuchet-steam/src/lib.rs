//! Steam content of Trebuchet: workshop mods and dedicated server files, and the Steam service around them.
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
//!
//! [`Steam`] is the port of `TrebuchetLib/Services/Steam.cs`: one operation at a time ([`status`]), mod details
//! from the Steam Web API ([`webapi`], [`mod_details`]), the workshop search ([`workshop_search`]), the update
//! status and housekeeping of the installed mods ([`storage`]), the server build and the server instances
//! ([`instances`]). Requests to the Steam network go through [`SteamCm`], implemented by the shared steamroom
//! connection ([`session`]).

pub mod app_info;
pub mod backend;
pub mod cm;
pub mod depot_config;
pub mod depotdownloader;
pub mod downloader;
pub mod instances;
pub mod layout;
pub mod mod_details;
pub mod session;
pub mod status;
pub mod steam;
pub mod steamroom_backend;
pub mod storage;
pub mod webapi;
pub mod workshop_search;

pub use app_info::{AppInfo, DepotFilter};
pub use backend::{
    AppInstall, AppRequest, BackendError, BackendKind, BackendSettings, ChunkLimit, ContentBackend, JobContext,
    ProgressEvent, UgcInstall, WorkshopItem,
};
pub use cm::{CmError, SteamCm};
pub use depot_config::{DepotConfigStore, UgcStatus};
pub use downloader::{ContentDownloader, ItemOutcome};
pub use instances::{InstanceError, InstanceFs, InstancePaths, ServerInstances};
pub use layout::WorkshopLayout;
pub use mod_details::{IncompatibleMods, ModDetails, PublishedMod, UgcFileStatus, WorkshopChange};
pub use session::SteamroomSession;
pub use status::{OperationGate, ProgressHub, ProgressView, StatusError, SteamProgress, SteamStatus};
pub use steam::{Steam, SteamError, SteamParts, SteamSettings};
pub use storage::RemovedMods;
pub use webapi::{PublishedFile, SteamWebApi, WebApiError};
pub use workshop_search::{WorkshopSearchPage, WorkshopSearchRequest, WorkshopSearchResult};
