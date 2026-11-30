//! Drives: network drives and free space (`DriveInfo.DriveType == DriveType.Network`, `DriveInfo.AvailableFreeSpace`).

use std::path::{Path, PathBuf};

/// The drive of `path` is a network drive (a mapped drive letter; a UNC path `\\server\share` too). Unknown drives
/// and other systems: `false`.
pub fn is_network_drive(path: &Path) -> bool {
    if path.as_os_str().to_string_lossy().trim_start().starts_with(r"\\") {
        return true;
    }
    #[cfg(windows)]
    {
        crate::win::drive::is_remote(path)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Bytes the current user can still write on the drive of `path` (the nearest existing folder above it counts).
/// `None` when it cannot be told.
pub fn free_space(path: &Path) -> Option<u64> {
    let existing = existing_ancestor(path)?;
    #[cfg(windows)]
    {
        crate::win::drive::free_bytes(&existing)
    }
    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(&existing).ok()?;
        Some(stat.f_bavail.saturating_mul(stat.f_frsize))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = existing;
        None
    }
}

fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    let full = crate::path::full_path(path).ok()?;
    full.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_paths_are_network_paths() {
        assert!(is_network_drive(Path::new(r"\\server\share\saves")));
        assert!(!is_network_drive(&std::env::temp_dir()));
    }

    #[test]
    fn free_space_of_a_missing_folder_is_that_of_its_drive() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a").join("b");
        let free = free_space(&missing).expect("the drive of a missing folder");
        // Other tests write to the same drive at the same time, so the two readings may differ a little.
        let of_drive = free_space(dir.path()).expect("the drive of the folder");
        assert!(free.abs_diff(of_drive) < 512 << 20, "{free} and {of_drive} are not the same drive");
    }
}
