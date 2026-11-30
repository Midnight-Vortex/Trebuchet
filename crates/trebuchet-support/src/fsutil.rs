//! Small file helpers shared by the modules of this crate.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

/// A save is written to this file first, then swapped in (`JsonFileStorage.TempSuffix`).
pub const TEMP_SUFFIX: &str = ".tmp";
/// The previous good version of a file (`JsonFileStorage.BackupSuffix`).
pub const BACKUP_SUFFIX: &str = ".bak";

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Writes `content` crash safe (port of `JsonFileStorage.WriteAllTextAtomic`): into `<path>.tmp`, flushed to disk,
/// then renamed over `path`. With `keep_backup` the replaced version stays as `<path>.bak`. The rename is tried three
/// times (a virus scanner can hold a file for a moment); on failure the temporary file is removed.
pub fn write_atomic(path: &Path, content: &[u8], keep_backup: bool) -> io::Result<()> {
    let temp = with_suffix(path, TEMP_SUFFIX);
    let result = (|| {
        {
            let mut file = File::create(&temp)?;
            file.write_all(content)?;
            // On disk before the rename: after a power loss the file must not be renamed but empty.
            file.sync_all()?;
        }
        let mut attempt = 1;
        loop {
            match swap_in(&temp, path, keep_backup) {
                Ok(()) => return Ok(()),
                Err(_) if attempt < 3 => {
                    attempt += 1;
                    thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error),
            }
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn swap_in(temp: &Path, path: &Path, keep_backup: bool) -> io::Result<()> {
    if keep_backup && path.is_file() {
        // `File.Replace` moves the old file to the backup; a copy keeps the rename below atomic on every platform.
        let _ = fs::copy(path, with_suffix(path, BACKUP_SUFFIX));
    }
    fs::rename(temp, path)
}

/// True for the Windows errors of a file held open by another program (`tot_lib.Utils.IsFileLocked`:
/// `ERROR_SHARING_VIOLATION` 32 and `ERROR_LOCK_VIOLATION` 33).
pub fn is_file_locked(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33))
}

/// Cuts `text` to at most `max_chars` characters (on a character boundary).
pub fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_keeps_a_backup_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crash-restarts.json");
        write_atomic(&path, b"[1]", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "[1]");
        assert!(!with_suffix(&path, BACKUP_SUFFIX).exists(), "no backup of a file that did not exist");
        write_atomic(&path, b"[2]", true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "[2]");
        assert_eq!(fs::read_to_string(with_suffix(&path, BACKUP_SUFFIX)).unwrap(), "[1]");
        assert!(!with_suffix(&path, TEMP_SUFFIX).exists());
    }

    #[test]
    fn atomic_write_into_a_missing_folder_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing").join("x.json");
        assert!(write_atomic(&path, b"x", true).is_err());
        assert!(!with_suffix(&path, TEMP_SUFFIX).exists());
    }

    #[test]
    fn truncation_respects_characters() {
        assert_eq!(truncate_chars("Grüße", 3), "Grü");
        assert_eq!(truncate_chars("abc", 10), "abc");
        assert_eq!(truncate_chars("", 0), "");
    }
}
