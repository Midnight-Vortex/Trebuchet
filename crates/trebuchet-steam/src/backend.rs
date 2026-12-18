//! The interface both download backends implement, and their settings.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Which implementation downloads from Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BackendKind {
    /// `steamroom`, a Rust implementation of the Steam content protocol (primary).
    #[default]
    Steamroom,
    /// An external DepotDownloader executable (secondary).
    DepotDownloader,
}

impl BackendKind {
    pub fn other(self) -> Self {
        match self {
            Self::Steamroom => Self::DepotDownloader,
            Self::DepotDownloader => Self::Steamroom,
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Steamroom => "steamroom",
            Self::DepotDownloader => "depotdownloader",
        })
    }
}

impl FromStr for BackendKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "steamroom" => Ok(Self::Steamroom),
            "depotdownloader" | "depot-downloader" | "depot" => Ok(Self::DepotDownloader),
            other => Err(format!("unknown download backend \"{other}\" (steamroom or depotdownloader)")),
        }
    }
}

/// User settings of the download (part of the Trebuchet settings later).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackendSettings {
    /// Backend that is tried first.
    pub primary: BackendKind,
    /// Try the other backend when the first one fails (not when the user cancelled).
    pub fallback: bool,
    /// Path of the DepotDownloader executable. `None`: `DepotDownloader(.exe)` next to Trebuchet or in `PATH`.
    pub depot_downloader_path: Option<PathBuf>,
    /// Parallel chunk downloads.
    pub max_downloads: usize,
}

impl Default for BackendSettings {
    fn default() -> Self {
        Self { primary: BackendKind::Steamroom, fallback: true, depot_downloader_path: None, max_downloads: 8 }
    }
}

/// A workshop item to install, as the Steam Web API describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorkshopItem {
    pub published_file_id: u64,
    /// App the item belongs to (440900 Live, 931180 PTC). Its depot holds the content.
    pub consumer_app_id: u32,
    /// `hcontent_file`: manifest of the current version. 0 when unknown (the backend looks it up).
    pub manifest_id: u64,
}

/// A workshop item that is installed now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UgcInstall {
    pub published_file_id: u64,
    pub consumer_app_id: u32,
    pub manifest_id: u64,
    pub dir: PathBuf,
}

/// An app (the dedicated server) to install or update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRequest {
    pub app_id: u32,
    /// Steam branch, "public" by default.
    pub branch: String,
    pub install_dir: PathBuf,
    /// Check every file against the manifest, not only the changed ones.
    pub validate: bool,
}

/// Result of an app download.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppInstall {
    /// Build ID of the branch, when the backend knows it.
    pub build_id: Option<u32>,
    /// Installed manifest of each depot.
    pub depots: Vec<(u32, u64)>,
}

/// Progress of a download, for the UI and the log.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgressEvent {
    Started {
        label: String,
        total_bytes: u64,
    },
    Bytes {
        done: u64,
        total: u64,
    },
    /// Progress in percent, when the backend only knows that (DepotDownloader output).
    Percent(f32),
    Message(String),
    Finished {
        label: String,
    },
    /// The outcome of a workshop item is final: installed and recorded in `depot.config`, or failed (after the
    /// fallback too). Sent by the downloader, not by a backend.
    Ended {
        installed: bool,
    },
    /// Bytes that came over the network (one chunk), for the speed; chunks reused from disk are not in it.
    Downloaded {
        bytes: u64,
    },
}

pub type ProgressSink = Arc<dyn Fn(ProgressEvent) + Send + Sync>;

/// What every job gets: cancellation, progress and limits.
#[derive(Clone)]
pub struct JobContext {
    pub cancel: CancellationToken,
    pub progress: Option<ProgressSink>,
    pub max_downloads: usize,
    /// Chunk requests shared by the items downloaded at the same time (see [`ChunkLimit`]); `None` for a single job.
    pub chunk_limit: Option<ChunkLimit>,
    /// Title of the workshop item, when the Web API told it (shown in the progress instead of the id).
    pub label: Option<String>,
}

/// One limit of chunk requests for all workshop items downloaded at the same time. Each steamroom job may then use
/// all `slots` (a big mod running alone gets them all) while together they never ask the CDN for more than that.
#[derive(Clone, Debug)]
pub struct ChunkLimit {
    /// Free requests.
    pub permits: Arc<tokio::sync::Semaphore>,
    /// The whole limit (the download slots of the settings).
    pub slots: usize,
}

impl ChunkLimit {
    pub fn new(slots: usize) -> Self {
        let slots = slots.max(1);
        Self { permits: Arc::new(tokio::sync::Semaphore::new(slots)), slots }
    }
}

impl JobContext {
    pub fn new(cancel: CancellationToken) -> Self {
        Self {
            cancel,
            progress: None,
            max_downloads: BackendSettings::default().max_downloads,
            chunk_limit: None,
            label: None,
        }
    }

    pub fn report(&self, event: ProgressEvent) {
        if let Some(sink) = &self.progress {
            sink(event);
        }
    }
}

impl fmt::Debug for JobContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobContext")
            .field("cancelled", &self.cancel.is_cancelled())
            .field("max_downloads", &self.max_downloads)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// The user cancelled. Never a reason to try the other backend.
    #[error("cancelled")]
    Cancelled,
    /// The backend cannot run at all (executable missing, Steam not reachable, not implemented yet).
    #[error("{backend} is not available: {reason}")]
    Unavailable { backend: BackendKind, reason: String },
    /// The download ran and failed.
    #[error("{backend} failed: {reason}")]
    Failed { backend: BackendKind, reason: String },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl BackendError {
    pub fn failed(backend: BackendKind, reason: impl fmt::Display) -> Self {
        Self::Failed { backend, reason: reason.to_string() }
    }

    pub fn unavailable(backend: BackendKind, reason: impl fmt::Display) -> Self {
        Self::Unavailable { backend, reason: reason.to_string() }
    }

    /// Whether the other backend may be tried after this error.
    pub fn allows_fallback(&self) -> bool {
        !matches!(self, Self::Cancelled)
    }
}

/// A way to download Steam content. Implemented by steamroom and DepotDownloader.
#[async_trait]
pub trait ContentBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// Downloads one workshop item into `dir` (the folder of the item, created by the caller).
    /// Files that are already right are kept; the item is complete when this returns `Ok`.
    async fn download_workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &Path,
        ctx: &JobContext,
    ) -> Result<UgcInstall, BackendError>;

    /// Installs or updates an app (the dedicated server) into `request.install_dir`.
    async fn download_app(&self, request: &AppRequest, ctx: &JobContext) -> Result<AppInstall, BackendError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_parsing() {
        assert_eq!("Steamroom".parse::<BackendKind>(), Ok(BackendKind::Steamroom));
        assert_eq!("depot".parse::<BackendKind>(), Ok(BackendKind::DepotDownloader));
        assert!("steamcmd".parse::<BackendKind>().is_err());
        assert_eq!(BackendKind::Steamroom.other(), BackendKind::DepotDownloader);
    }

    #[test]
    fn settings_default_to_steamroom_with_fallback() {
        let s: BackendSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.primary, BackendKind::Steamroom);
        assert!(s.fallback);
        let s: BackendSettings = serde_json::from_str(r#"{"primary":"DepotDownloader","fallback":false}"#).unwrap();
        assert_eq!(s.primary, BackendKind::DepotDownloader);
        assert!(!s.fallback);
    }
}
