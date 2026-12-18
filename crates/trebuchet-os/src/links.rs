//! Directory junctions and symbolic links.
//!
//! * The `*_link` functions are `IOsPlatformSpecific` (`tot-lib/OsSpecific/OsPlatformWindows.cs`,
//!   `OsPlatformLinux.cs`): junctions on Windows, symbolic links on Linux.
//! * [`junction`] is `JunctionPoint.cs` itself (Windows only).
//! * [`resolve_reparse_point_chain`] and [`resolve_reparse_points_in_path`] are the `Tools.cs` helpers that map a
//!   path through junctions to its physical location: Windows RedirectionGuard refuses some file accesses through
//!   junctions (error 448), the INI writers and the mod mismatch log use the physical path.
//! * [`replace_with_link`] is `SavedDirectorySwitch.ReplaceWithLink`, [`setup_game_saved_junction`] the junction rule of
//!   `AppFiles.SetupFolders`.

use crate::path::full_path;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Default number of junction hops followed by the resolve functions (`maxHops = 5`).
pub const DEFAULT_MAX_HOPS: usize = 5;

/// Infix of the backup that [`replace_with_link`] keeps while it switches: `Saved.trebuchet-backup-<guid>`.
pub const BACKUP_INFIX: &str = ".trebuchet-backup-";

/// `IOsPlatformSpecific.IsSymbolicLink`.
///
/// Windows: a junction (`JunctionPoint.Exists`) or a file carrying a reparse point. Directory symbolic links made
/// with `mklink /D` are not links here, exactly as in the C# version. Linux: a symbolic link; a missing path is not.
pub fn is_link(path: &Path) -> io::Result<bool> {
    #[cfg(windows)]
    {
        if junction::exists(path)? {
            return Ok(true);
        }
        Ok(file_exists(path) && is_reparse_point(path))
    }
    #[cfg(not(windows))]
    {
        match fs::symlink_metadata(path) {
            Ok(metadata) => Ok(metadata.file_type().is_symlink()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// `IOsPlatformSpecific.GetSymbolicLinkTarget`: the full path the link points at, `None` when the path is no link
/// (the C# version returns an empty string). A relative symlink target is taken from the folder of the link.
pub fn link_target(path: &Path) -> io::Result<Option<PathBuf>> {
    #[cfg(windows)]
    {
        if junction::exists(path)? {
            return junction::target(path).map(Some);
        }
        if file_exists(path) && is_reparse_point(path) {
            return resolve_symlink_target(path).map(Some);
        }
        Ok(None)
    }
    #[cfg(not(windows))]
    {
        if !is_link(path)? {
            return Ok(None);
        }
        resolve_symlink_target(path).map(Some)
    }
}

/// `IOsPlatformSpecific.MakeSymbolicLink`: a directory link at `path` to `target` (a junction on Windows).
///
/// An existing link at `path` is replaced; any other existing file or directory is an error ("Can't setup Symbolic
/// link at …"). On Windows the target must exist; on Linux the target is written as given.
pub fn make_directory_link(path: &Path, target: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        if dir_exists(path) && is_reparse_point(path) {
            junction::delete(path)?;
        } else if dir_exists(path) || file_exists(path) {
            return Err(cannot_setup(path));
        }
        junction::create(path, target, true)
    }
    #[cfg(not(windows))]
    {
        if is_link(path)? {
            fs::remove_file(path)?;
        } else if dir_exists(path) || file_exists(path) {
            return Err(cannot_setup(path));
        }
        std::os::unix::fs::symlink(target, path)
    }
}

/// `IOsPlatformSpecific.MakeFileSymbolicLink`: a file symbolic link (on Windows with
/// `SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE`, to the full target path). An existing file at `link` is replaced,
/// a directory is an error.
pub fn make_file_link(link: &Path, target: &Path) -> io::Result<()> {
    if dir_exists(link) {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            format!("Can't create file symbolic link at {}: path is a directory.", link.display()),
        ));
    }
    #[cfg(windows)]
    {
        if file_exists(link) {
            fs::remove_file(link)?;
        }
        crate::win::junction::create_file_symlink(link, &full_path(target)?)
    }
    #[cfg(not(windows))]
    {
        if file_exists(link) || is_link(link)? {
            fs::remove_file(link)?;
        }
        std::os::unix::fs::symlink(target, link)
    }
}

/// Removes only a junction (a symlink on Unix). Never recursively deletes a directory.
pub fn remove_directory_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    #[cfg(windows)]
    if junction::exists(path)? {
        return junction::delete(path);
    }
    #[cfg(not(windows))]
    if is_link(path)? {
        return fs::remove_file(path);
    }
    Err(io::Error::new(io::ErrorKind::InvalidInput, format!("Not a directory link: {}", path.display())))
}

/// `IOsPlatformSpecific.RemoveSymbolicLink`.
///
/// Removes a file link, or a directory link (junction). **A real directory is deleted with all its contents**, as in
/// the C# version (callers use it on `Saved` folders that are expected to be links). A plain file is left alone.
pub fn remove_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        if file_exists(path) && is_reparse_point(path) {
            fs::remove_file(path)
        } else if dir_exists(path) && is_reparse_point(path) {
            junction::delete(path)
        } else if dir_exists(path) {
            fs::remove_dir_all(path)
        } else {
            Ok(())
        }
    }
    #[cfg(not(windows))]
    {
        if is_link(path)? {
            fs::remove_file(path)
        } else if dir_exists(path) {
            fs::remove_dir_all(path)
        } else {
            Ok(())
        }
    }
}

/// `OsPlatformSpecificExtensions.RemoveAllSymbolicLinks`: removes every directory link below `directory`.
///
/// Links are not followed while searching (the C# enumeration could descend into them and remove links inside the
/// linked folder).
pub fn remove_all_links(directory: &Path) -> io::Result<()> {
    let mut pending = vec![directory.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            if dir_exists(&path) && is_reparse_point(&path) {
                remove_link(&path)?;
            } else if dir_exists(&path) {
                pending.push(path);
            }
        }
    }
    Ok(())
}

/// `Tools.IsSymbolicLink`: a directory that is a reparse point (junction or symbolic link).
pub fn is_directory_link(path: &Path) -> bool {
    dir_exists(path) && is_reparse_point(path)
}

/// `File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint)`: the entry itself (not its target) is a reparse
/// point on Windows or a symbolic link elsewhere. A missing path is not.
pub fn is_reparse_point(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        #[cfg(windows)]
        Ok(metadata) => {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        }
        #[cfg(not(windows))]
        Ok(metadata) => metadata.file_type().is_symlink(),
        Err(_) => false,
    }
}

/// `Tools.ResolveReparsePointChain`: follows junctions at `path` itself (not inside it) to the final physical folder,
/// at most `max_hops` times. Errors end the chain. Outside Windows the full path is returned unchanged.
pub fn resolve_reparse_point_chain(path: &Path, max_hops: usize) -> io::Result<PathBuf> {
    Ok(follow_junctions(full_path(path)?, max_hops))
}

#[cfg(windows)]
fn follow_junctions(mut current: PathBuf, max_hops: usize) -> PathBuf {
    for _ in 0..max_hops {
        match junction::exists(&current) {
            Ok(true) => {}
            _ => break,
        }
        match junction::target(&current).and_then(|target| full_path(&target)) {
            Ok(target) => current = target,
            Err(_) => break,
        }
    }
    current
}

#[cfg(not(windows))]
fn follow_junctions(current: PathBuf, _max_hops: usize) -> PathBuf {
    current
}

/// `Tools.ResolveReparsePointsInPath`: resolves every junction along `path` (e.g. `Saved` → profile and then a nested
/// `Saved\Config` link) so that file I/O uses the physical location. Outside Windows the full path is returned.
pub fn resolve_reparse_points_in_path(path: &Path, max_hops: usize) -> io::Result<PathBuf> {
    let full = full_path(path)?;
    #[cfg(windows)]
    {
        use std::path::Component;
        if max_hops == 0 {
            return Ok(full);
        }
        let mut prefix = PathBuf::new();
        let mut segments = Vec::new();
        for component in full.components() {
            match component {
                Component::Normal(segment) => segments.push(segment.to_os_string()),
                other => prefix.push(other.as_os_str()),
            }
        }
        if segments.is_empty() {
            return resolve_reparse_point_chain(&full, DEFAULT_MAX_HOPS);
        }
        for (index, segment) in segments.iter().enumerate() {
            prefix.push(segment);
            let is_directory_prefix = index < segments.len() - 1 || dir_exists(&prefix);
            if !is_directory_prefix {
                break;
            }
            if !junction::exists(&prefix)? {
                continue;
            }
            let mut combined = resolve_reparse_point_chain(&prefix, DEFAULT_MAX_HOPS)?;
            for rest in &segments[index + 1..] {
                combined.push(rest);
            }
            return resolve_reparse_points_in_path(&combined, max_hops - 1);
        }
        Ok(full)
    }
    #[cfg(not(windows))]
    {
        let _ = max_hops;
        Ok(full)
    }
}

/// `SavedDirectorySwitch.ReplaceWithLink`: turns the real folder `saved_directory` into a link to `link_target`.
///
/// The folder is first renamed to a unique sibling `<name>.trebuchet-backup-<guid>` (same volume). If the link cannot
/// be made, the half-made link (or the empty folder) is removed as far as possible and the backup is always renamed
/// back, then the error is returned; if even that rename fails, the error names the backup. After a successful switch
/// the backup is deleted; if that fails, its path is returned so the caller can tell the user where the old data
/// still is.
pub fn replace_with_link(saved_directory: &Path, link_target: &Path) -> io::Result<Option<PathBuf>> {
    replace_with_link_using(saved_directory, link_target, make_directory_link, remove_half_made_link)
}

fn replace_with_link_using(
    saved_directory: &Path,
    link_target: &Path,
    make_link: impl FnOnce(&Path, &Path) -> io::Result<()>,
    clean_up: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<Option<PathBuf>> {
    let source = full_path(saved_directory)?;
    if is_link(&source)? {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Expected an ordinary Saved directory."));
    }
    let mut backup = source.clone().into_os_string();
    backup.push(BACKUP_INFIX);
    backup.push(uuid::Uuid::new_v4().simple().to_string());
    let backup = PathBuf::from(backup);
    fs::rename(&source, &backup)?;
    if let Err(error) = make_link(&source, link_target) {
        // Best effort: whatever is left at `source`, the original folder must go back.
        let _ = clean_up(&source);
        if let Err(restore) = fs::rename(&backup, &source) {
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "{error}; the original folder could not be put back ({restore}) and is now at {}",
                    backup.display()
                ),
            ));
        }
        return Err(error);
    }
    match fs::remove_dir_all(&backup) {
        Ok(()) => Ok(None),
        Err(_) => Ok(Some(backup)),
    }
}

/// Removes what a failed [`make_directory_link`] left at `path`: a link, or an empty folder.
fn remove_half_made_link(path: &Path) -> io::Result<()> {
    if is_link(path)? {
        remove_link(path)
    } else if dir_exists(path) && fs::read_dir(path)?.next().is_none() {
        fs::remove_dir(path)
    } else {
        Ok(())
    }
}

/// The junction rule of `AppFiles.SetupFolders`: creates `empty` (`EmptyGame`) and, when `primary` (`GameSaved`) is
/// not a link yet, makes it a link to `empty`. A real `GameSaved` folder is an error.
pub fn setup_game_saved_junction(primary: &Path, empty: &Path) -> io::Result<()> {
    fs::create_dir_all(empty)?;
    if !is_link(primary)? {
        make_directory_link(primary, empty)?;
    }
    Ok(())
}

/// Port of `tot-lib/OsSpecific/JunctionPoint.cs`: NTFS junction points. Every function returns an
/// [`io::ErrorKind::Unsupported`] error outside Windows.
pub mod junction {
    use std::io;
    use std::path::{Path, PathBuf};

    /// `JunctionPoint.Create`: a junction at `junction` to the existing directory `target`. With `overwrite` an
    /// existing (empty) directory at `junction` is reused, otherwise it is an error. The missing folder is created.
    pub fn create(junction: &Path, target: &Path, overwrite: bool) -> io::Result<()> {
        #[cfg(windows)]
        return crate::win::junction::create(junction, target, overwrite);
        #[cfg(not(windows))]
        {
            let _ = (junction, target, overwrite);
            Err(crate::unsupported("Junction points"))
        }
    }

    /// `JunctionPoint.Delete`: removes the junction and its folder; nothing happens when the path does not exist, a
    /// file is an error.
    pub fn delete(junction: &Path) -> io::Result<()> {
        #[cfg(windows)]
        return crate::win::junction::delete(junction);
        #[cfg(not(windows))]
        {
            let _ = junction;
            Err(crate::unsupported("Junction points"))
        }
    }

    /// `JunctionPoint.Exists`: the path is a junction (`false` for a missing path or a plain folder).
    pub fn exists(path: &Path) -> io::Result<bool> {
        #[cfg(windows)]
        return crate::win::junction::exists(path);
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(crate::unsupported("Junction points"))
        }
    }

    /// `JunctionPoint.GetTarget`: the target of the junction; an error when the path is not one.
    pub fn target(junction: &Path) -> io::Result<PathBuf> {
        #[cfg(windows)]
        return crate::win::junction::target(junction);
        #[cfg(not(windows))]
        {
            let _ = junction;
            Err(crate::unsupported("Junction points"))
        }
    }
}

#[cfg(windows)]
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// `Directory.Exists`: on Windows the entry itself is a directory (a junction with a missing target counts), on Linux
/// the path leads to a directory (links followed).
pub(crate) fn dir_exists(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0)
    }
    #[cfg(not(windows))]
    {
        path.is_dir()
    }
}

/// `File.Exists`: an entry that is not a directory (on Windows the entry itself; on Linux a dangling link counts).
pub(crate) fn file_exists(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY == 0)
    }
    #[cfg(not(windows))]
    {
        match fs::metadata(path) {
            Ok(metadata) => !metadata.is_dir(),
            Err(_) => fs::symlink_metadata(path).is_ok(),
        }
    }
}

/// `ResolveLinkTarget(path, new FileInfo(path).LinkTarget)`.
fn resolve_symlink_target(link: &Path) -> io::Result<PathBuf> {
    let target = fs::read_link(link)?;
    if target.as_os_str().is_empty() {
        return Ok(target);
    }
    if target.is_absolute() {
        return full_path(&target);
    }
    match link.parent() {
        Some(parent) => full_path(&parent.join(target)),
        None => Ok(target),
    }
}

fn cannot_setup(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, format!("Can't setup Symbolic link at {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_links_point_at_their_target_and_are_replaced() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("a.txt"), "first").unwrap();
        fs::write(second.join("a.txt"), "second").unwrap();
        let link = root.path().join("Saved");

        assert!(!is_link(&link).unwrap());
        assert_eq!(link_target(&link).unwrap(), None);
        make_directory_link(&link, &first).unwrap();
        assert!(is_link(&link).unwrap());
        assert!(is_directory_link(&link));
        assert!(is_reparse_point(&link));
        assert_eq!(link_target(&link).unwrap(), Some(full_path(&first).unwrap()));
        assert_eq!(fs::read_to_string(link.join("a.txt")).unwrap(), "first");

        // Retarget: an existing link is replaced.
        make_directory_link(&link, &second).unwrap();
        assert_eq!(fs::read_to_string(link.join("a.txt")).unwrap(), "second");

        remove_link(&link).unwrap();
        assert!(!link.exists() && fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_to_string(second.join("a.txt")).unwrap(), "second", "the target survives");
        remove_link(&link).unwrap();
    }

    #[test]
    fn a_real_folder_or_file_is_never_turned_into_a_link() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::create_dir_all(&target).unwrap();
        let folder = root.path().join("folder");
        fs::create_dir_all(&folder).unwrap();
        let error = make_directory_link(&folder, &target).unwrap_err();
        assert!(error.to_string().starts_with("Can't setup Symbolic link at"));
        let file = root.path().join("file");
        fs::write(&file, "x").unwrap();
        assert!(make_directory_link(&file, &target).is_err());
        assert!(make_file_link(&folder, &file).is_err(), "a file link never replaces a folder");
    }

    #[test]
    fn remove_link_deletes_real_folders_but_not_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Saved");
        fs::create_dir_all(folder.join("deep")).unwrap();
        fs::write(folder.join("deep").join("game.db"), "x").unwrap();
        remove_link(&folder).unwrap();
        assert!(!folder.exists());
        let file = root.path().join("file.txt");
        fs::write(&file, "x").unwrap();
        remove_link(&file).unwrap();
        assert!(file.exists());
    }

    #[test]
    #[cfg_attr(windows, ignore = "file symbolic links need developer mode or elevation on Windows")]
    fn file_links_replace_files() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.ini");
        fs::write(&target, "content").unwrap();
        let link = root.path().join("link.ini");
        fs::write(&link, "old file").unwrap();
        make_file_link(&link, &target).unwrap();
        assert!(is_link(&link).unwrap());
        assert_eq!(fs::read_to_string(&link).unwrap(), "content");
        assert_eq!(link_target(&link).unwrap(), Some(full_path(&target).unwrap()));
        remove_link(&link).unwrap();
        assert!(!link.exists());
        assert!(target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn relative_link_targets_are_taken_from_the_link_folder() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("data")).unwrap();
        let link = root.path().join("data").join("link.ini");
        make_file_link(&link, Path::new("../target.ini")).unwrap();
        assert_eq!(link_target(&link).unwrap(), Some(full_path(&root.path().join("target.ini")).unwrap()));
    }

    #[test]
    fn remove_all_links_keeps_folders_and_targets() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "x").unwrap();
        let tree = root.path().join("tree");
        fs::create_dir_all(tree.join("a").join("b")).unwrap();
        make_directory_link(&tree.join("a").join("link"), &target).unwrap();
        make_directory_link(&tree.join("a").join("b").join("link"), &target).unwrap();
        remove_all_links(&tree).unwrap();
        assert!(tree.join("a").join("b").is_dir());
        assert!(fs::symlink_metadata(tree.join("a").join("link")).is_err());
        assert!(fs::symlink_metadata(tree.join("a").join("b").join("link")).is_err());
        assert!(target.join("keep.txt").exists());
    }

    #[test]
    fn resolve_functions_follow_links_on_windows_only() {
        let root = tempfile::tempdir().unwrap();
        let physical = root.path().join("profile");
        fs::create_dir_all(physical.join("Config")).unwrap();
        let link = root.path().join("Saved");
        make_directory_link(&link, &physical).unwrap();
        let inside = link.join("Config").join("Engine.ini");
        let chain = resolve_reparse_point_chain(&link, DEFAULT_MAX_HOPS).unwrap();
        let in_path = resolve_reparse_points_in_path(&inside, DEFAULT_MAX_HOPS).unwrap();
        if cfg!(windows) {
            assert_eq!(chain, full_path(&physical).unwrap());
            assert_eq!(in_path, full_path(&physical.join("Config").join("Engine.ini")).unwrap());
        } else {
            assert_eq!(chain, full_path(&link).unwrap());
            assert_eq!(in_path, full_path(&inside).unwrap());
        }
        remove_link(&link).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn nested_junctions_resolve_in_path() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let config = root.path().join("config");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(&config).unwrap();
        let saved = root.path().join("Saved");
        make_directory_link(&saved, &profile).unwrap();
        make_directory_link(&profile.join("Config"), &config).unwrap();
        let resolved =
            resolve_reparse_points_in_path(&saved.join("Config").join("Game.ini"), DEFAULT_MAX_HOPS).unwrap();
        assert_eq!(resolved, full_path(&config.join("Game.ini")).unwrap());
        assert!(junction::exists(&saved).unwrap());
        assert!(!junction::exists(&config).unwrap());
        assert!(junction::target(&config).is_err());
        remove_link(&profile.join("Config")).unwrap();
        remove_link(&saved).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn junction_api_is_unsupported_outside_windows() {
        let error = junction::exists(Path::new("/tmp")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn replace_with_link_switches_and_cleans_up() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path().join("Saved");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join("game.db"), "original save").unwrap();
        let managed = root.path().join("managed");
        fs::create_dir_all(&managed).unwrap();
        fs::write(managed.join("game.db"), "managed save").unwrap();

        assert_eq!(replace_with_link(&saved, &managed).unwrap(), None, "successful switch cleans up its backup");
        assert!(is_link(&saved).unwrap());
        assert_eq!(fs::read_to_string(saved.join("game.db")).unwrap(), "managed save");
        let backups = fs::read_dir(root.path())
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("Saved.trebuchet-backup-"))
            .count();
        assert_eq!(backups, 0, "successful switch leaves no obsolete backup");
        assert!(replace_with_link(&saved, &managed).is_err(), "a link is not an ordinary Saved directory");
        remove_link(&saved).unwrap();
    }

    #[test]
    fn replace_with_link_restores_the_original_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path().join("Saved");
        fs::create_dir_all(saved.join("Logs")).unwrap();
        fs::write(saved.join("game.db"), "original save").unwrap();
        // Windows: a junction needs an existing target. Linux: symlink(2) refuses an empty target.
        let target = if cfg!(windows) { root.path().join("missing-link-target") } else { PathBuf::new() };
        assert!(replace_with_link(&saved, &target).is_err());
        assert!(!is_link(&saved).unwrap());
        assert_eq!(fs::read_to_string(saved.join("game.db")).unwrap(), "original save");
        assert!(saved.join("Logs").is_dir());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1, "no backup left behind");
    }

    #[test]
    fn replace_with_link_puts_the_original_back_even_when_the_clean_up_fails() {
        let root = tempfile::tempdir().unwrap();
        let saved = root.path().join("Saved");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join("game.db"), "original save").unwrap();
        // The failed link leaves a folder with content in the way, which no system replaces (a lone file in the way
        // is replaced by the rename on Windows, and the original simply goes back): the original cannot go back.
        let make_link = |source: &Path, _: &Path| {
            fs::create_dir_all(source)?;
            fs::write(source.join("half made"), "x")?;
            Err(io::Error::other("link failed"))
        };
        let error = replace_with_link_using(&saved, root.path(), make_link, remove_half_made_link).unwrap_err();
        let backup = fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().contains(BACKUP_INFIX))
            .expect("the original is kept as the backup");
        assert!(error.to_string().contains(&*backup.to_string_lossy()), "{error}");
        assert_eq!(fs::read_to_string(backup.join("game.db")).unwrap(), "original save");

        // A clean-up that fails part way still renames the original back.
        let other = root.path().join("Other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("game.db"), "other save").unwrap();
        let error = replace_with_link_using(
            &other,
            root.path(),
            |_, _| Err(io::Error::other("link failed")),
            |_| Err(io::Error::other("clean-up failed")),
        );
        assert_eq!(error.unwrap_err().to_string(), "link failed");
        assert_eq!(fs::read_to_string(other.join("game.db")).unwrap(), "other save");
    }

    #[test]
    fn game_saved_junction_points_at_empty_game() {
        let root = tempfile::tempdir().unwrap();
        let primary = root.path().join("GameSaved");
        let empty = root.path().join("EmptyGame");
        setup_game_saved_junction(&primary, &empty).unwrap();
        assert!(empty.is_dir());
        assert!(is_link(&primary).unwrap());
        assert_eq!(link_target(&primary).unwrap(), Some(full_path(&empty).unwrap()));
        // A second start keeps the existing link, whatever it points at.
        let other = root.path().join("profile");
        fs::create_dir_all(&other).unwrap();
        make_directory_link(&primary, &other).unwrap();
        setup_game_saved_junction(&primary, &empty).unwrap();
        assert_eq!(link_target(&primary).unwrap(), Some(full_path(&other).unwrap()));
        remove_link(&primary).unwrap();
    }
}
