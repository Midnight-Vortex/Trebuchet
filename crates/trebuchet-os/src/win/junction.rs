#![allow(unsafe_code)]
//! NTFS junction points through `DeviceIoControl` (port of `tot-lib/OsSpecific/JunctionPoint.cs`) and file symbolic
//! links (`OsPlatformWindows.MakeFileSymbolicLink`).

use super::wide;
use crate::context;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_NOT_A_REPARSE_POINT, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, CreateSymbolicLinkW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, MAXIMUM_REPARSE_DATA_BUFFER_SIZE, OPEN_EXISTING,
    SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{FSCTL_DELETE_REPARSE_POINT, FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT};
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;

/// Tells NTFS that the path is not to be interpreted (`NonInterpretedPathPrefix`).
const NON_INTERPRETED_PREFIX: &str = r"\??\";
/// `ReparseTag`, `ReparseDataLength`, `Reserved` and the four name offsets/lengths before `PathBuffer`.
const HEADER_LEN: usize = 16;
/// `SYMBOLIC_LINK_FLAG_FILE`.
const SYMBOLIC_LINK_FLAG_FILE: u32 = 0;

/// `JunctionPoint.Create`: a junction at `junction` to the directory `target`. With `overwrite` an existing empty
/// directory (or reparse point) is reused, otherwise an existing directory is an error.
pub(crate) fn create(junction: &Path, target: &Path, overwrite: bool) -> io::Result<()> {
    let target = crate::path::full_path(target)?;
    if !crate::links::dir_exists(&target) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Target path does not exist or is not a directory."));
    }
    if crate::links::dir_exists(junction) {
        if !overwrite {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Directory already exists and overwrite parameter is false.",
            ));
        }
    } else {
        std::fs::create_dir_all(junction)?;
    }

    let handle = open_reparse_point(junction, GENERIC_WRITE)?;
    let mut substitute: Vec<u16> = NON_INTERPRETED_PREFIX.encode_utf16().collect();
    substitute.extend(strip_verbatim(&target).as_os_str().encode_wide());
    let name_len = substitute.len() * 2;
    if HEADER_LEN + name_len + 4 > MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Target path is too long for a junction point."));
    }
    // Same layout as the C# version: substitute name, NUL, empty print name, NUL.
    let mut buffer = Vec::with_capacity(HEADER_LEN + name_len + 4);
    buffer.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buffer.extend_from_slice(&((name_len + 12) as u16).to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes());
    buffer.extend_from_slice(&(name_len as u16).to_le_bytes());
    buffer.extend_from_slice(&((name_len + 2) as u16).to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes());
    for unit in substitute {
        buffer.extend_from_slice(&unit.to_le_bytes());
    }
    buffer.extend_from_slice(&[0; 4]);

    let mut returned = 0u32;
    // SAFETY: `handle` is an open handle, `buffer` is a readable allocation of the given length that outlives the
    // synchronous call, no output buffer and no OVERLAPPED are passed.
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(context("Unable to create junction point.", io::Error::last_os_error()));
    }
    Ok(())
}

/// `JunctionPoint.Delete`: removes the junction and the directory it occupies. Nothing to do when the path does not
/// exist; a file is an error.
pub(crate) fn delete(junction: &Path) -> io::Result<()> {
    if !crate::links::dir_exists(junction) {
        if crate::links::file_exists(junction) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Path is not a junction point."));
        }
        return Ok(());
    }
    {
        let handle = open_reparse_point(junction, GENERIC_WRITE)?;
        let mut header = Vec::with_capacity(8);
        header.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        header.extend_from_slice(&[0; 4]);
        let mut returned = 0u32;
        // SAFETY: `handle` is open, `header` is an 8-byte readable buffer that outlives the synchronous call.
        let ok = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_DELETE_REPARSE_POINT,
                header.as_ptr().cast(),
                header.len() as u32,
                null_mut(),
                0,
                &mut returned,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(context("Unable to delete junction point.", io::Error::last_os_error()));
        }
    }
    std::fs::remove_dir(junction).map_err(|error| context("Unable to delete junction point.", error))
}

/// `JunctionPoint.Exists`: the path is a directory holding a mount point reparse tag.
pub(crate) fn exists(path: &Path) -> io::Result<bool> {
    if !crate::links::dir_exists(path) {
        return Ok(false);
    }
    let handle = open_reparse_point(path, FILE_READ_ATTRIBUTES)?;
    Ok(read_target(&handle)?.is_some())
}

/// `JunctionPoint.GetTarget`: the target, without the `\??\` prefix.
pub(crate) fn target(junction: &Path) -> io::Result<PathBuf> {
    let handle = open_reparse_point(junction, FILE_READ_ATTRIBUTES)?;
    read_target(&handle)?.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Path is not a junction point."))
}

/// `OsPlatformWindows.MakeFileSymbolicLink`, last step: `CreateSymbolicLink` with the unprivileged flag (developer
/// mode makes it work without elevation).
pub(crate) fn create_file_symlink(link: &Path, target: &Path) -> io::Result<()> {
    let link = wide(link);
    let target = wide(target);
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
    let ok = unsafe {
        CreateSymbolicLinkW(
            link.as_ptr(),
            target.as_ptr(),
            SYMBOLIC_LINK_FLAG_FILE | SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE,
        )
    };
    if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn read_target(handle: &OwnedHandle) -> io::Result<Option<PathBuf>> {
    let mut buffer = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE as usize];
    let mut returned = 0u32;
    // SAFETY: `handle` is open, `buffer` is a writable allocation of the given length that outlives the call.
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            null(),
            0,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut returned,
            null_mut(),
        )
    };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_A_REPARSE_POINT as i32) {
            return Ok(None);
        }
        return Err(context("Unable to get information about junction point.", error));
    }
    Ok(parse_mount_point(&buffer[..(returned as usize).min(buffer.len())]))
}

/// The substitute name of a mount point reparse buffer, without `\??\`; `None` for other tags.
fn parse_mount_point(data: &[u8]) -> Option<PathBuf> {
    let u16_at = |offset: usize| data.get(offset..offset + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let tag = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?);
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return None;
    }
    let offset = usize::from(u16_at(8)?);
    let length = usize::from(u16_at(10)?);
    let bytes = data.get(HEADER_LEN + offset..HEADER_LEN + offset + length)?;
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    let text = OsString::from_wide(&units);
    let prefix: Vec<u16> = NON_INTERPRETED_PREFIX.encode_utf16().collect();
    if units.starts_with(&prefix) {
        return Some(PathBuf::from(OsString::from_wide(&units[prefix.len()..])));
    }
    Some(PathBuf::from(text))
}

/// `\\?\C:\x` → `C:\x`: a junction names the plain path after `\??\`.
fn strip_verbatim(path: &Path) -> PathBuf {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    if units.starts_with(&verbatim) && units.get(verbatim.len() + 1) == Some(&(b':' as u16)) {
        return PathBuf::from(OsString::from_wide(&units[verbatim.len()..]));
    }
    path.to_path_buf()
}

/// `JunctionPoint.OpenReparsePoint`: the reparse point itself, not its target.
///
/// Reading uses `FILE_READ_ATTRIBUTES` instead of `GENERIC_READ` (enough for `FSCTL_GET_REPARSE_POINT`): folders that
/// deny listing, like the "My Music" junction in Documents, can still be inspected.
fn open_reparse_point(path: &Path, access: u32) -> io::Result<OwnedHandle> {
    let name = wide(path);
    // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call; null security attributes and template
    // handle are allowed.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(context("Unable to open reparse point.", io::Error::last_os_error()));
    }
    // SAFETY: `handle` is a valid handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mount_point_buffers() {
        let target: Vec<u16> = r"\??\C:\Data\GameSaved".encode_utf16().collect();
        let mut data = Vec::new();
        data.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
        data.extend_from_slice(&((target.len() * 2 + 12) as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0, 0, 0]);
        data.extend_from_slice(&((target.len() * 2) as u16).to_le_bytes());
        data.extend_from_slice(&((target.len() * 2 + 2) as u16).to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        for unit in &target {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        data.extend_from_slice(&[0; 4]);
        assert_eq!(parse_mount_point(&data), Some(PathBuf::from(r"C:\Data\GameSaved")));
        data[0] = 0x0C; // IO_REPARSE_TAG_SYMLINK
        assert_eq!(parse_mount_point(&data), None);
    }

    #[test]
    fn strips_verbatim_disk_prefix() {
        assert_eq!(strip_verbatim(Path::new(r"\\?\C:\x")), PathBuf::from(r"C:\x"));
        assert_eq!(strip_verbatim(Path::new(r"C:\x")), PathBuf::from(r"C:\x"));
    }
}
