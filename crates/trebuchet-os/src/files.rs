//! File and folder checks and actions: files held by another process (`Launcher.CanReplaceModFiles`,
//! `Utils.IsFileLocked`), writable folders (`Utils.IsDirectoryWritable`, `AppFiles.IsDirectoryValidForData`),
//! "Open folder" (`explorer.exe <dir>`) and `SetEveryoneAccess` of the legacy upgrade.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// `ERROR_SHARING_VIOLATION`.
pub const ERROR_SHARING_VIOLATION: i32 = 32;
/// `ERROR_LOCK_VIOLATION`.
pub const ERROR_LOCK_VIOLATION: i32 = 33;

/// Opens `path` for reading with no sharing (`FileShare.None`): fails while another process has the file open (on
/// Windows by the share mode; on Linux by an advisory lock, as .NET does).
pub fn open_exclusive(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    if !crate::unix::lock::try_lock_exclusive(&file)? {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            format!("{} is used by another process", path.display()),
        ));
    }
    Ok(file)
}

/// The file exists and another process holds it open (the game client still uses a mod file).
pub fn is_file_in_use(path: &Path) -> bool {
    path.is_file() && open_exclusive(path).is_err()
}

/// `Launcher.CanReplaceModFiles` for one folder: every file directly in `folder` can be opened exclusively. A missing
/// folder holds nothing; a file that vanishes or cannot be opened means "not now".
pub fn can_replace_files_in(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return !folder.is_dir();
    };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let path = entry.path();
        // `Directory.EnumerateFiles`: folders, junctions included, are not files.
        if crate::links::dir_exists(&path) {
            continue;
        }
        if open_exclusive(&path).is_err() {
            return false;
        }
    }
    true
}

/// `Utils.IsFileLocked`: the error is a sharing or lock violation (Windows codes 32 and 33; on Linux the advisory
/// lock of [`open_exclusive`]). Such operations are retried every second in `Operations.OnBoardingSafeIO`.
pub fn is_file_locked_error(error: &io::Error) -> bool {
    if cfg!(windows) {
        matches!(crate::os_error_code(error), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
    } else {
        error.kind() == io::ErrorKind::WouldBlock
    }
}

/// `Utils.IsDirectoryWritable`: a new file can be created in `folder` (it is removed again). With `create_missing`
/// the folder is created first (the `TrebuchetLib/Tools.cs` variant); without, a missing folder is not writable.
pub fn is_directory_writable(folder: &Path, create_missing: bool) -> bool {
    if create_missing && fs::create_dir_all(folder).is_err() {
        return false;
    }
    let probe = folder.join(random_file_name());
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// `AppFiles.IsDirectoryValidForData`: not empty, an existing folder, writable.
pub fn is_directory_valid_for_data(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.is_dir() && is_directory_writable(path, false)
}

/// `Path.GetRandomFileName`: 8 random characters, a dot, 3 random characters.
fn random_file_name() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}.{}", &id[..8], &id[8..11])
}

/// "Open folder": `explorer.exe <dir>` on Windows (`FileMenuViewModel`), `xdg-open <dir>` on Linux. The program is
/// started and not waited for.
pub fn open_folder(dir: &Path) -> io::Result<()> {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        return Err(crate::unsupported("Opening a folder"));
    };
    std::process::Command::new(program).arg(dir).spawn().map(|_| ())
}

/// The address is a web page (`http://` or `https://` without spaces and control characters): the only kind
/// [`open_web`] gives to the shell, which would start a program or open a file for anything else.
pub fn is_web_address(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|rest| !rest.is_empty()) && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// `Utils.OpenWeb`: opens the web page in the browser of the user (through the shell on Windows, `xdg-open` on
/// Linux). The browser is started and not waited for.
pub fn open_web(url: &str) -> io::Result<()> {
    if !is_web_address(url) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a web address: {url}")));
    }
    #[cfg(windows)]
    {
        crate::win::shell::execute(Path::new(url), "", None)
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open").arg(url).spawn().map(|_| ())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(crate::unsupported("Opening a web page"))
    }
}

/// `TrebuchetOsWindows.SetEveryoneAccess`: gives "Everyone" full control on every folder and file **below** `dir`
/// (not on `dir` itself, as in the C# version). Folders get the entry with object and container inheritance that does
/// not propagate further, files without inheritance. Links are not followed. Unsupported outside Windows (the C#
/// Linux version threw `NotImplementedException`).
pub fn set_everyone_access(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut folders = Vec::new();
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(&folder)? {
                let path = entry?.path();
                if crate::links::dir_exists(&path) {
                    if !crate::links::is_reparse_point(&path) {
                        pending.push(path.clone());
                    }
                    folders.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        for folder in &folders {
            crate::win::security::grant_everyone_full_control(folder, true)?;
        }
        for file in &files {
            crate::win::security::grant_everyone_full_control(file, false)?;
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err(crate::unsupported("SetEveryoneAccess"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_web_address("https://steamcommunity.com/sharedfiles/filedetails/?id=3051234567"));
        assert!(is_web_address("HTTP://example.org"));
        for other in
            ["", "https://", "calc.exe", r"C:\Windows\notepad.exe", "file:///C:/x", "https://a b", "https://a\n"]
        {
            assert!(!is_web_address(other), "{other:?}");
            assert_eq!(open_web(other).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }

    /// Opens a real page in the browser of this computer: only for a look by hand
    /// (`cargo test -p trebuchet-os -- --ignored opens_a_page`).
    #[test]
    #[ignore = "opens the browser"]
    fn opens_a_page_in_the_browser() {
        open_web("https://steamcommunity.com/sharedfiles/filedetails/?id=880454836").unwrap();
    }

    #[test]
    fn exclusive_open_detects_files_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("mods");
        fs::create_dir_all(mods.join("sub")).unwrap();
        let pak = mods.join("Mod.pak");
        fs::write(&pak, "data").unwrap();
        crate::links::make_directory_link(&mods.join("linked"), &mods.join("sub")).unwrap();
        assert!(!is_file_in_use(&pak));
        assert!(can_replace_files_in(&mods), "folders and linked folders are not files");
        {
            let _held = open_exclusive(&pak).unwrap();
            assert!(is_file_in_use(&pak));
            assert!(!can_replace_files_in(&mods));
            let error = open_exclusive(&pak).unwrap_err();
            assert!(is_file_locked_error(&error), "{error}");
        }
        assert!(!is_file_in_use(&pak), "released with the handle");
        assert!(can_replace_files_in(&mods));
        assert!(can_replace_files_in(&dir.path().join("missing")));
        assert!(!is_file_in_use(&dir.path().join("missing.pak")));
        assert!(!is_file_locked_error(&io::Error::from(io::ErrorKind::NotFound)));
    }

    #[test]
    fn writable_folders() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_directory_writable(dir.path(), false));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "the probe file is removed");
        let missing = dir.path().join("a").join("b");
        assert!(!is_directory_writable(&missing, false));
        assert!(!is_directory_valid_for_data(&missing));
        assert!(is_directory_writable(&missing, true));
        assert!(is_directory_valid_for_data(&missing));
        assert!(!is_directory_valid_for_data(Path::new("")));
        let file = dir.path().join("file");
        fs::write(&file, "x").unwrap();
        assert!(!is_directory_valid_for_data(&file));
    }

    #[test]
    fn random_names_look_like_dotnet() {
        let name = random_file_name();
        assert_eq!(name.len(), 12);
        assert_eq!(name.as_bytes()[8], b'.');
    }

    #[cfg(not(windows))]
    #[test]
    fn everyone_access_is_windows_only() {
        assert_eq!(set_everyone_access(Path::new("/tmp")).unwrap_err().kind(), io::ErrorKind::Unsupported);
    }

    #[cfg(windows)]
    #[test]
    fn everyone_access_below_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a").join("b")).unwrap();
        fs::write(dir.path().join("a").join("file.txt"), "x").unwrap();
        set_everyone_access(dir.path()).unwrap();
    }
}
