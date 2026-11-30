//! Housekeeping of the installed workshop items: the IDs in `depot.config`, "Remove unused mods" and the reset
//! behind "Verify files" (port of `Steam.GetUGCFileIdsFromStorage`, `ClearUGCFileIdsFromStorage`, `ClearSteamCache`
//! and of `Operations.CountUnusedMods`/`RemoveUnusedMods`).

use crate::layout::WorkshopLayout;
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use tracing::{info, warn};
use trebuchet_core::constants::WORKSHOP_CLIENT_APPS;

/// Workshop items recorded in `depot.config`, sorted (`Steam.GetUGCFileIdsFromStorage`).
pub fn installed_ugc_ids(layout: &WorkshopLayout) -> Vec<u64> {
    let mut ids: Vec<u64> = layout.load_store().installed_ugc_manifest_ids.keys().copied().collect();
    ids.sort_unstable();
    ids
}

/// Forgets workshop items in `depot.config` (`Steam.ClearUGCFileIdsFromStorage`).
pub fn clear_ugc_ids(layout: &WorkshopLayout, ids: &[u64]) -> io::Result<()> {
    let mut store = layout.load_store();
    for id in ids {
        store.remove_ugc(*id);
    }
    store.save()
}

/// Installed workshop items that no mod list and no sync profile uses (`Operations.CountUnusedMods`).
/// `used` holds the mods of every mod list and every sync profile: servers and the client can use both.
pub fn unused_mods(layout: &WorkshopLayout, used: &HashSet<u64>) -> Vec<u64> {
    installed_ugc_ids(layout).into_iter().filter(|id| !used.contains(id)).collect()
}

/// What "Remove unused mods" did.
#[derive(Debug, Default)]
pub struct RemovedMods {
    /// Items removed from `depot.config`.
    pub ids: Vec<u64>,
    /// Item folders that were deleted.
    pub deleted: Vec<PathBuf>,
    /// Item folders that could not be deleted.
    pub failed: Vec<(PathBuf, io::Error)>,
}

/// "Remove unused mods" of the toolbox (`Operations.RemoveUnusedMods`): the unused items leave `depot.config` and
/// their folders (`Workshop/<app>/<id>`, Live and PTC) are deleted. `progress(done, count)` follows the deletions.
pub fn remove_unused_mods(
    layout: &WorkshopLayout,
    used: &HashSet<u64>,
    mut progress: impl FnMut(usize, usize),
) -> io::Result<RemovedMods> {
    let ids = unused_mods(layout, used);
    clear_ugc_ids(layout, &ids)?;
    info!("Cleaning unused mods");
    let mut report = RemovedMods { ids, ..Default::default() };
    let count = report.ids.len();
    for (done, id) in report.ids.iter().enumerate() {
        for app in WORKSHOP_CLIENT_APPS {
            let dir = layout.item_dir(app, *id);
            if !dir.is_dir() {
                continue;
            }
            info!("{}", dir.display());
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => report.deleted.push(dir),
                Err(e) => {
                    warn!("cannot delete {}: {e}", dir.display());
                    report.failed.push((dir, e));
                }
            }
        }
        progress(done + 1, count);
    }
    Ok(report)
}

/// Deletes the depot config directory (`Steam.ClearSteamCache`, the first step of "Verify files"): every workshop
/// item counts as not installed and is verified by its next download. The launcher then also invalidates the
/// instance copies and the mod details cache and runs the server and mod updates.
pub fn clear_steam_cache(layout: &WorkshopLayout) -> io::Result<()> {
    let dir = layout.config_dir();
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depot_config::UgcStatus;
    use std::fs;

    fn installed(layout: &WorkshopLayout, app: u32, id: u64) {
        let dir = layout.item_dir(app, id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Mod.pak"), b"pak").unwrap();
        let mut store = layout.load_store();
        store.set_ugc_manifest(id, 7);
        store.save().unwrap();
    }

    #[test]
    fn removes_only_unused_mods() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        installed(&layout, 440_900, 1);
        installed(&layout, 440_900, 2);
        installed(&layout, 931_180, 3);
        installed(&layout, 440_900, 3);
        let mut store = layout.load_store();
        store.installed_manifest_ids.insert(443_031, 9);
        store.save().unwrap();

        assert_eq!(installed_ugc_ids(&layout), [1, 2, 3]);
        let used: HashSet<u64> = [2, 99].into();
        assert_eq!(unused_mods(&layout, &used), [1, 3]);

        let mut steps = Vec::new();
        let report = remove_unused_mods(&layout, &used, |done, count| steps.push((done, count))).unwrap();
        assert_eq!(report.ids, [1, 3]);
        assert_eq!(report.deleted.len(), 3);
        assert!(report.failed.is_empty());
        assert_eq!(steps, [(1, 2), (2, 2)]);
        assert!(!layout.item_dir(440_900, 1).exists());
        assert!(!layout.item_dir(931_180, 3).exists());
        assert!(layout.item_dir(440_900, 2).join("Mod.pak").exists());

        let store = layout.load_store();
        assert_eq!(installed_ugc_ids(&layout), [2]);
        assert_eq!(store.ugc_status(2, 7), UgcStatus::UpToDate);
        assert_eq!(store.installed_manifest_ids.get(&443_031), Some(&9), "server manifests stay");
    }

    #[test]
    fn verify_files_clears_the_depot_config() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        clear_steam_cache(&layout).unwrap();
        installed(&layout, 440_900, 1);
        assert!(layout.depot_config_path().exists());
        clear_steam_cache(&layout).unwrap();
        assert!(!layout.config_dir().exists());
        assert_eq!(layout.load_store().ugc_status(1, 7), UgcStatus::Missing);
        assert!(layout.item_dir(440_900, 1).join("Mod.pak").exists(), "the files stay for the verification");
    }

    #[test]
    fn clear_ids() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        installed(&layout, 440_900, 1);
        installed(&layout, 440_900, 2);
        clear_ugc_ids(&layout, &[1, 5]).unwrap();
        assert_eq!(installed_ugc_ids(&layout), [2]);
    }
}
