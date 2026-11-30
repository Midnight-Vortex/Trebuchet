//! The one Steam service of the window (`Steam.cs` as a singleton): mod details, mod downloads, workshop search, the
//! server instances. The mod list editor, the sync lists and the toolbox use it directly; the launcher gets the same
//! `Arc`. The downloaders follow the settings (`downloads.json`, `MaxDownloads`, `VerifyAll`).

use std::sync::Arc;
use trebuchet_core::GameEdition;
use trebuchet_launcher::system::OsInstanceFs;
use trebuchet_steam::{Steam, SteamSettings};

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
