//! Folder layout of the downloaded mods, identical to the C# version.
//!
//! ```text
//! <data directory>/Workshop/                   (default %ProgramData%\totchinuko\trebuchet\Workshop)
//!   .DepotDownloader/depot.config               installed manifests (see depot_config)
//!   <consumer app id>/<published file id>/...   files of one workshop item (*.pak, or *.ucas + *.utoc)
//! ```
//!
//! The workshop folder is shared by all editions.

use crate::depot_config::{CONFIG_DIR, DEPOT_CONFIG, DepotConfigStore};
use std::fs;
use std::path::{Path, PathBuf};
use trebuchet_core::constants::{APP_ID_LIVE_CLIENT, APP_ID_PTC_CLIENT, FOLDER_WORKSHOP};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopLayout {
    root: PathBuf,
}

impl WorkshopLayout {
    /// `root` is the workshop folder itself (`<data directory>/Workshop`).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Layout below a Trebuchet data directory (`AppSetup.GetWorkshopFolder`).
    pub fn in_data_dir(data_dir: impl AsRef<Path>) -> Self {
        Self::new(data_dir.as_ref().join(FOLDER_WORKSHOP))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_dir(&self) -> PathBuf {
        self.root.join(CONFIG_DIR)
    }

    pub fn depot_config_path(&self) -> PathBuf {
        self.config_dir().join(DEPOT_CONFIG)
    }

    pub fn load_store(&self) -> DepotConfigStore {
        DepotConfigStore::load(self.depot_config_path())
    }

    /// Folder of one workshop item.
    pub fn item_dir(&self, consumer_app_id: u32, published_file_id: u64) -> PathBuf {
        self.root.join(consumer_app_id.to_string()).join(published_file_id.to_string())
    }

    /// The file a mod list names for a workshop item (`AppFilesEx.TryGetModPath`): the first `*.pak`
    /// of its folder, or, for an Enhanced IoStore mod (`*.ucas` + `*.utoc`), the first file of it.
    /// The Live client folder is looked at first, then the PTC one.
    pub fn resolve_mod_file(&self, published_file_id: u64) -> Option<PathBuf> {
        [APP_ID_LIVE_CLIENT, APP_ID_PTC_CLIENT]
            .into_iter()
            .find_map(|app| resolve_in_folder(&self.item_dir(app, published_file_id)))
    }
}

fn resolve_in_folder(folder: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    // Directory.GetFiles has no defined order either; sorting makes the choice stable.
    files.sort();
    let has_ext = |p: &PathBuf, ext: &str| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext));
    if let Some(pak) = files.iter().find(|p| has_ext(p, "pak")) {
        return Some(pak.clone());
    }
    let io_store = files.iter().any(|p| has_ext(p, "ucas")) && files.iter().any(|p| has_ext(p, "utoc"));
    if io_store { files.into_iter().next() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let layout = WorkshopLayout::in_data_dir("/data");
        assert_eq!(layout.depot_config_path(), PathBuf::from("/data/Workshop/.DepotDownloader/depot.config"));
        assert_eq!(layout.item_dir(440_900, 123), PathBuf::from("/data/Workshop/440900/123"));
    }

    #[test]
    fn resolves_pak_then_io_store_then_ptc() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());

        let legacy = layout.item_dir(440_900, 1);
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("Mod.pak"), b"").unwrap();
        assert_eq!(layout.resolve_mod_file(1), Some(legacy.join("Mod.pak")));

        let enhanced = layout.item_dir(440_900, 2);
        fs::create_dir_all(&enhanced).unwrap();
        fs::write(enhanced.join("Mod.utoc"), b"").unwrap();
        assert_eq!(layout.resolve_mod_file(2), None);
        fs::write(enhanced.join("Mod.ucas"), b"").unwrap();
        assert_eq!(layout.resolve_mod_file(2), Some(enhanced.join("Mod.ucas")));

        let ptc = layout.item_dir(931_180, 3);
        fs::create_dir_all(&ptc).unwrap();
        fs::write(ptc.join("Mod.PAK"), b"").unwrap();
        assert_eq!(layout.resolve_mod_file(3), Some(ptc.join("Mod.PAK")));

        assert_eq!(layout.resolve_mod_file(4), None);
    }
}
