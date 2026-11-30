//! The one Steam service of the window (`Steam.cs` as a singleton): mod details, mod downloads, workshop search, the
//! server instances. The mod list editor, the sync lists and the toolbox use it directly; the launcher gets the same
//! `Arc`. The downloaders follow the settings (`downloads.json`, `MaxDownloads`, `VerifyAll`).

use async_trait::async_trait;
use std::io;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_steam::{InstanceFs, Steam, SteamSettings};

/// Links and copies of the server instances through `trebuchet-os` (junctions on Windows, the copy engine).
pub struct OsInstanceFs;

#[async_trait]
impl InstanceFs for OsInstanceFs {
    fn remove_link(&self, path: &Path) -> io::Result<()> {
        trebuchet_os::links::remove_link(path)
    }

    async fn deep_copy(&self, from: &Path, to: &Path, cancel: &CancellationToken) -> io::Result<()> {
        trebuchet_os::copy::copy_directory(from, to, cancel.clone(), Default::default()).await.map_err(|e| match e {
            trebuchet_os::copy::CopyError::Io(e) => e,
            other => io::Error::other(other.to_string()),
        })
    }
}

/// The settings of the service from the settings files.
pub fn settings(store: &crate::store::Store) -> SteamSettings {
    SteamSettings { backend: store.backend.clone(), verify_all: store.config.verify_all }
}

/// The service for the data folder of the settings; `None` when it cannot be made (no HTTP client).
pub fn create(store: &crate::store::Store, edition: GameEdition) -> Option<Arc<Steam>> {
    let data_dir = store.paths().data_root();
    match Steam::with_steamroom(&data_dir, edition, settings(store), Arc::new(OsInstanceFs)) {
        Ok(steam) => Some(Arc::new(steam)),
        Err(e) => {
            tracing::error!("Steam is not available: {e}");
            None
        }
    }
}
