#![allow(unsafe_code)]
//! `GetDriveTypeW` and `GetDiskFreeSpaceExW`.

use super::wide;
use std::path::{Component, Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW};

/// `DRIVE_REMOTE`.
const DRIVE_REMOTE: u32 = 4;

/// The root of the drive of `path` (`C:\`), as `GetDriveTypeW` wants it.
fn drive_root(path: &Path) -> Option<PathBuf> {
    let full = crate::path::full_path(path).ok()?;
    match full.components().next()? {
        Component::Prefix(prefix) => {
            let mut root = PathBuf::from(prefix.as_os_str());
            root.push(r"\");
            Some(root)
        }
        _ => None,
    }
}

pub(crate) fn is_remote(path: &Path) -> bool {
    let Some(root) = drive_root(path) else { return false };
    let root = wide(root);
    // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

pub(crate) fn free_bytes(folder: &Path) -> Option<u64> {
    let folder = wide(folder);
    let mut available = 0u64;
    // SAFETY: `folder` is NUL-terminated UTF-16; `available` is writable, the other outputs may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut available, null_mut(), null_mut()) };
    (ok != 0).then_some(available)
}
