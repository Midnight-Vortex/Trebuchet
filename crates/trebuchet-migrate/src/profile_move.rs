//! Moving the saves and profiles of one edition (game saves, server saves, mod lists, sync lists, backups) to another
//! root (port of `TrebuchetLib/ProfileDirectoryMove.cs`): copy, compare, then the caller switches the settings and
//! restarts, and the old folders are removed at the next start ([`finish_cleanup`]). Nothing is ever merged into
//! folders that hold data, links are never followed, and the extracted mods inside a save are left behind (the game
//! makes them again).
//!
//! Everything here blocks; the app runs it on a worker thread.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    FOLDER_BACKUP, FOLDER_CLIENT_PROFILES, FOLDER_EXTRACTED_MODS, FOLDER_MODLIST_PROFILES, FOLDER_SERVER_PROFILES,
    FOLDER_SYNC_PROFILES,
};
use trebuchet_os::copy::{CopyError, CopyOptions, copy_directory_blocking, entries};
use trebuchet_os::path::{CaseRule, full_path, is_same_or_under, paths_equal};

/// Name of the note that marks a copy as not in use yet.
const MARKER: &str = ".trebuchet-move-unfinished";

/// What stands against a new directory for the saves and profiles (`ProfileDirectoryCheck`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryCheck {
    Ok,
    /// It is the directory in use.
    Same,
    /// Missing or not writable.
    Invalid,
    /// A network path: the game reaches its saves through a junction, which cannot point there.
    Network,
    /// Inside the saves in use (or they inside it), or inside a folder that is not for them (the game).
    Overlap,
    /// It already holds saves or profiles: they are never mixed with the ones in use.
    HasData,
    /// It holds a folder with a name of ours (Backups) that is not from Trebuchet: nothing is put into it.
    Occupied,
    /// It holds what a move that did not finish left behind ([`discard`] removes it).
    Unfinished,
}

/// Why a copy did not complete.
#[derive(Debug, thiserror::Error)]
pub enum MoveError {
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

impl From<CopyError> for MoveError {
    fn from(error: CopyError) -> Self {
        match error {
            CopyError::Cancelled => Self::Cancelled,
            other => Self::Failed(other.to_string()),
        }
    }
}

impl From<io::Error> for MoveError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// The folders of an edition below the root, relative to it (`GetItems`).
pub fn items(edition: GameEdition) -> Vec<PathBuf> {
    let version = Path::new(edition.version_folder());
    vec![
        version.join(FOLDER_CLIENT_PROFILES),
        version.join(FOLDER_SERVER_PROFILES),
        version.join(FOLDER_MODLIST_PROFILES),
        version.join(FOLDER_SYNC_PROFILES),
        // The backups of Legacy lie next to its edition folder (BackupManager).
        if edition == GameEdition::Legacy { PathBuf::from(FOLDER_BACKUP) } else { version.join(FOLDER_BACKUP) },
    ]
}

/// `Check`: whether `target_root` can take the saves and profiles now in `source_root`. `forbidden`: folders the
/// target must not lie in (the game, the workshop, the server installations, the Saved link).
pub fn check(source_root: &Path, target_root: &Path, edition: GameEdition, forbidden: &[PathBuf]) -> DirectoryCheck {
    let text = target_root.as_os_str().to_string_lossy();
    if text.trim().is_empty() {
        return DirectoryCheck::Invalid;
    }
    // Told from the path alone: asking a server that does not answer takes long.
    if text.trim_start().starts_with(r"\\") {
        return DirectoryCheck::Network;
    }
    if !trebuchet_os::files::is_directory_valid_for_data(target_root) {
        return DirectoryCheck::Invalid;
    }
    let (Ok(source), Ok(target)) = (full_path(source_root), full_path(target_root)) else {
        return DirectoryCheck::Invalid;
    };
    if paths_equal(&source, &target, CaseRule::Platform) {
        return DirectoryCheck::Same;
    }
    if trebuchet_os::drive::is_network_drive(&target) {
        return DirectoryCheck::Network;
    }
    if forbidden.iter().filter(|x| !x.as_os_str().is_empty()).any(|x| is_same_or_under(&target, x, CaseRule::Platform))
    {
        return DirectoryCheck::Overlap;
    }

    let items = items(edition);
    for item in &items {
        let from = source.join(item);
        let to = target.join(item);
        if is_same_or_under(&to, &from, CaseRule::Platform)
            || is_same_or_under(&from, &to, CaseRule::Platform)
            || is_same_or_under(&target, &from, CaseRule::Platform)
        {
            return DirectoryCheck::Overlap;
        }
    }
    if marker_of(&target, edition).is_file() {
        return DirectoryCheck::Unfinished;
    }
    let version = Path::new(edition.version_folder());
    let in_edition = items.iter().filter(|x| x.starts_with(version)).any(|x| has_entries(&target.join(x)));
    let beside = items.iter().filter(|x| !x.starts_with(version)).any(|x| has_entries(&target.join(x)));
    // A Backups folder next to no saves of ours (Legacy keeps its backups beside the edition folder) belongs to
    // someone else.
    if beside && !in_edition {
        return DirectoryCheck::Occupied;
    }
    if in_edition { DirectoryCheck::HasData } else { DirectoryCheck::Ok }
}

/// `FindLinks`: folders below the saves and profiles that are links (junctions, symbolic links), relative to the
/// root: a save kept on another drive through a link. The copy leaves links out, so such a save would be missing in
/// the new directory and its link would be removed with the old one: a move is refused while there are any.
pub fn find_links(root: &Path, edition: GameEdition, token: &CancellationToken) -> Result<Vec<PathBuf>, MoveError> {
    let root = full_path(root)?;
    let mut links = Vec::new();
    for item in items(edition) {
        let folder = root.join(item);
        if folder.is_dir() && !trebuchet_os::links::is_reparse_point(&folder) {
            let skip = skip_of(&folder);
            find_links_in(&folder, skip.as_ref(), &root, &mut links, token)?;
        }
    }
    Ok(links)
}

fn find_links_in(
    folder: &Path,
    skip: &(dyn Fn(&Path) -> bool + Send + Sync),
    root: &Path,
    links: &mut Vec<PathBuf>,
    token: &CancellationToken,
) -> Result<(), MoveError> {
    for child in fs::read_dir(folder)? {
        if token.is_cancelled() {
            return Err(MoveError::Cancelled);
        }
        let child = child?;
        let path = child.path();
        let kind = child.file_type()?;
        if trebuchet_os::links::is_reparse_point(&path) || kind.is_symlink() {
            if is_dir_like(&path) {
                links.push(path.strip_prefix(root).map(Path::to_path_buf).unwrap_or(path));
            }
        } else if kind.is_dir() && !skip(&path) {
            find_links_in(&path, skip, root, links, token)?;
        }
    }
    Ok(())
}

/// A link that points to a folder (or a dangling folder link: `EnumerateDirectories` lists junctions either way).
fn is_dir_like(path: &Path) -> bool {
    path.is_dir() || fs::symlink_metadata(path).map(|m| !m.is_file()).unwrap_or(false)
}

/// `Measure`: files and bytes of the folders of the edition, as the move copies them.
pub fn measure(root: &Path, edition: GameEdition, token: Option<&CancellationToken>) -> Result<(u64, u64), MoveError> {
    let (files, bytes, _) = stamp(root, edition, token, false)?;
    Ok((files, bytes))
}

/// Files, bytes and the times of the last change: tells whether something wrote into the folders in the meantime.
fn stamp(
    root: &Path,
    edition: GameEdition,
    token: Option<&CancellationToken>,
    times: bool,
) -> Result<(u64, u64, u128), MoveError> {
    let (mut files, mut bytes, mut changed) = (0u64, 0u64, 0u128);
    for item in items(edition) {
        let folder = root.join(item);
        if !folder.is_dir() {
            continue;
        }
        let skip = skip_of(&folder);
        for entry in entries(&folder, token, Some(skip.as_ref())) {
            let entry = entry?;
            if entry.is_dir {
                continue;
            }
            files += 1;
            bytes += entry.len;
            if times {
                let modified = fs::metadata(&entry.path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                changed = changed.wrapping_add(modified);
            }
        }
    }
    Ok((files, bytes, changed))
}

/// `CopyAsync`: copies the folders of the edition to the target and compares files and bytes; it fails when the
/// source changed in the meantime. The target folders must be empty ([`check`] is Ok) and the source free of links
/// ([`find_links`]). When it fails or is cancelled, what was copied is removed again: the source is never touched. A
/// note in the edition folder of the target marks the copy as not in use yet: it stays until [`finish_cleanup`] (the
/// settings were switched) or [`discard`] removes it, so a copy that a crash or power loss left behind is never taken
/// for saves.
pub fn copy(
    source_root: &Path,
    target_root: &Path,
    edition: GameEdition,
    progress: Option<Arc<dyn Fn(f64) + Send + Sync>>,
    token: &CancellationToken,
) -> Result<(), MoveError> {
    let items = items(edition);
    // Checked again here, outside the clean-up: a failed copy removes the target folders, which must be its own.
    if items.iter().any(|x| has_entries(&target_root.join(x))) {
        return Err(MoveError::Failed("The target already holds saves or profiles.".into()));
    }
    let links = find_links(source_root, edition, token)?;
    if !links.is_empty() {
        let list: Vec<String> = links.iter().map(|x| x.display().to_string()).collect();
        return Err(MoveError::Failed(format!("Saves that are links cannot be moved: {}", list.join(", "))));
    }
    let result = copy_inner(source_root, target_root, edition, &items, progress.clone(), token);
    if result.is_err() {
        discard(target_root, edition);
    }
    result
}

fn copy_inner(
    source_root: &Path,
    target_root: &Path,
    edition: GameEdition,
    items: &[PathBuf],
    progress: Option<Arc<dyn Fn(f64) + Send + Sync>>,
    token: &CancellationToken,
) -> Result<(), MoveError> {
    // The edition folder is what tells a later start that the directory is there.
    fs::create_dir_all(target_root.join(edition.version_folder()))?;
    fs::write(
        marker_of(target_root, edition),
        "Trebuchet copies saves and profiles into this folder. Until this file is gone the copy is not in use and may be incomplete.",
    )?;
    let before = stamp(source_root, edition, Some(token), true)?;
    let count = items.len() as f64;
    for (index, item) in items.iter().enumerate() {
        let from = source_root.join(item);
        if !from.is_dir() {
            continue;
        }
        let to = target_root.join(item);
        let mut options = CopyOptions { skip: Some(skip_of(&from)), ..CopyOptions::default() };
        if let Some(progress) = progress.clone() {
            let part = index as f64;
            options.progress = Some(Arc::new(move |value: f64| progress((part + value.clamp(0.0, 1.0)) / count)));
        }
        copy_directory_blocking(&from, &to, token, options)?;
        copy_attributes(&from, &to, token)?;
    }

    let expected = measure(source_root, edition, Some(token))?;
    let copied = measure(target_root, edition, Some(token))?;
    if expected != copied {
        return Err(MoveError::Failed(format!(
            "The copy differs from the original ({} of {} files, {} of {} bytes).",
            copied.0, expected.0, copied.1, expected.1
        )));
    }
    if stamp(source_root, edition, Some(token), true)? != before {
        return Err(MoveError::Failed("The saves or profiles changed while they were copied.".into()));
    }
    if let Some(progress) = progress {
        progress(1.0);
    }
    Ok(())
}

/// Write protection is kept (a write protected ini the game must not rewrite); the copy only moves content.
fn copy_attributes(from: &Path, to: &Path, token: &CancellationToken) -> Result<(), MoveError> {
    let skip = skip_of(from);
    for entry in entries(from, Some(token), Some(skip.as_ref())) {
        let entry = entry?;
        if entry.is_dir {
            continue;
        }
        let readonly = fs::metadata(&entry.path).map(|m| m.permissions().readonly()).unwrap_or(false);
        if !readonly {
            continue;
        }
        let Ok(relative) = entry.path.strip_prefix(from) else { continue };
        let target = to.join(relative);
        let mut permissions = fs::metadata(&target)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&target, permissions)?;
    }
    Ok(())
}

/// `Discard`: removes a copy that is not in use (a failed or abandoned move, or what an unfinished one left behind)
/// with its note. The note stays when not everything could be removed, so the rest is still known as a leftover.
pub fn discard(root: &Path, edition: GameEdition) -> bool {
    if !delete(root, edition) {
        return false;
    }
    remove_marker(root, edition);
    true
}

fn marker_of(root: &Path, edition: GameEdition) -> PathBuf {
    root.join(edition.version_folder()).join(MARKER)
}

fn remove_marker(root: &Path, edition: GameEdition) {
    let marker = marker_of(root, edition);
    if marker.is_file() {
        // A note that stays only makes a later move clean up once more.
        let _ = fs::remove_file(&marker);
    }
    remove_empty_edition_folder(root, edition);
}

fn remove_empty_edition_folder(root: &Path, edition: GameEdition) {
    let version = root.join(edition.version_folder());
    if version.is_dir()
        && !trebuchet_os::links::is_reparse_point(&version)
        && fs::read_dir(&version).map(|mut d| d.next().is_none()).unwrap_or(false)
    {
        // An empty folder that stays is no harm.
        let _ = fs::remove_dir(&version);
    }
}

/// `Delete`: removes the folders of the edition below the root, then the edition folder when that left it empty. A
/// link is removed as a link, what it points to stays. Best effort; `true` when nothing of them is left.
pub fn delete(root: &Path, edition: GameEdition) -> bool {
    let mut clean = true;
    for item in items(edition) {
        clean &= delete_tree(&root.join(item));
    }
    remove_empty_edition_folder(root, edition);
    clean
}

fn delete_tree(folder: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(folder) else { return true };
    if trebuchet_os::links::is_reparse_point(folder) || meta.file_type().is_symlink() {
        return trebuchet_os::links::remove_link(folder).is_ok();
    }
    if !meta.is_dir() {
        return true;
    }
    let Ok(children) = fs::read_dir(folder) else { return false };
    let mut clean = true;
    for child in children {
        let Ok(child) = child else {
            clean = false;
            continue;
        };
        let path = child.path();
        let is_dir = child.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir || trebuchet_os::links::is_reparse_point(&path) {
            clean &= delete_tree(&path);
            continue;
        }
        if let Ok(meta) = fs::metadata(&path) {
            let mut permissions = meta.permissions();
            if permissions.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = fs::set_permissions(&path, permissions);
            }
        }
        clean &= fs::remove_file(&path).is_ok();
    }
    if clean {
        clean = fs::remove_dir(folder).is_ok();
    }
    clean
}

/// `FinishCleanup`: after a move and the restart, removes the folders the data was moved away from (`old`, the value
/// of `ProfileDirectoryCleanup`) and the note that marked the copy as not in use. The old folders go only when the
/// directory in use (`current`) is another one and holds at least what they hold. While the directory in use is not
/// there (drive not connected) nothing is done and `None` comes back: the caller keeps `ProfileDirectoryCleanup` and
/// tries again at the next start. Otherwise it returns what was done, for the log, and the caller clears
/// `ProfileDirectoryCleanup` and saves the settings.
pub fn finish_cleanup(old: &str, current: &Path, edition: GameEdition) -> Option<String> {
    if old.trim().is_empty() {
        return None;
    }
    let current = full_path(current).unwrap_or_else(|_| current.to_path_buf());
    if !current.join(edition.version_folder()).is_dir() {
        tracing::info!(
            "The old saves and profiles in {old} are kept for now: the directory in use ({}) is not there.",
            current.display()
        );
        return None;
    }
    let old_path = Path::new(old);
    let result = if paths_equal(old_path, &current, CaseRule::Platform) {
        format!("The old saves and profiles in {old} were kept: it is the directory in use.")
    } else {
        match (measure(old_path, edition, None), measure(&current, edition, None)) {
            (Ok(was), Ok(now)) if now.0 < was.0 || now.1 < was.1 => format!(
                "The old saves and profiles in {old} were kept: the directory in use holds less ({} of {} files, {} of {} bytes). Compare them by hand.",
                now.0, was.0, now.1, was.1
            ),
            (Ok(_), Ok(_)) => {
                if delete(old_path, edition) {
                    format!("The saves and profiles were moved, the old ones in {old} are removed.")
                } else {
                    format!(
                        "The saves and profiles were moved, but not all old files in {old} could be removed. Remove them by hand."
                    )
                }
            }
            (Err(e), _) | (_, Err(e)) => format!("The old saves and profiles in {old} could not be removed ({e})."),
        }
    };
    remove_marker(&current, edition);
    Some(result)
}

/// `MapPath`: the same place below the new root when `path` lies in a folder that was moved, otherwise `None`.
pub fn map_path(path: &Path, source_root: &Path, target_root: &Path, edition: GameEdition) -> Option<PathBuf> {
    let full = full_path(path).ok()?;
    let source = full_path(source_root).ok()?;
    let target = full_path(target_root).ok()?;
    for item in items(edition) {
        let from = source.join(&item);
        if is_same_or_under(&full, &from, CaseRule::Platform) {
            let rest = full.components().skip(from.components().count()).collect::<PathBuf>();
            return Some(target.join(&item).join(rest));
        }
    }
    None
}

/// The extracted mods of a save: `<item>\<save>\ExtractedMods` (the game writes them into its Saved folder).
fn skip_of(item: &Path) -> Arc<dyn Fn(&Path) -> bool + Send + Sync> {
    let root = full_path(item).unwrap_or_else(|_| item.to_path_buf());
    Arc::new(move |folder: &Path| {
        let named = folder.file_name().is_some_and(|n| {
            if cfg!(windows) {
                n.to_string_lossy().eq_ignore_ascii_case(FOLDER_EXTRACTED_MODS)
            } else {
                n == FOLDER_EXTRACTED_MODS
            }
        });
        named && folder.parent().and_then(Path::parent).is_some_and(|p| paths_equal(p, &root, CaseRule::Platform))
    })
}

fn has_entries(folder: &Path) -> bool {
    match fs::read_dir(folder) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        // Not readable: counted as holding something, nothing is put there.
        Err(_) => folder.exists(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITION: GameEdition = GameEdition::Enhanced;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Saves of the Enhanced edition below `root`, with extracted mods in a game save.
    fn saves(root: &Path) {
        let version = root.join("Enhanced");
        write(&version.join("ClientProfiles/Main/game.db"), "game");
        write(&version.join("ClientProfiles/Main/ExtractedMods/mod.pak"), "extracted");
        write(&version.join("ServerProfiles/Server/profile.json"), "{}");
        write(&version.join("Modlists/List.json"), "{}");
        write(&version.join("Backups/2026-01-01/game.db"), "backup");
    }

    #[test]
    fn items_put_legacy_backups_beside_the_edition() {
        assert!(items(GameEdition::Legacy).contains(&PathBuf::from("Backups")));
        assert!(items(EDITION).contains(&Path::new("Enhanced").join("Backups")));
    }

    #[test]
    fn check_tells_what_stands_against_a_target() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old");
        saves(&source);
        let target = dir.path().join("new");
        fs::create_dir_all(&target).unwrap();
        assert_eq!(check(&source, &target, EDITION, &[]), DirectoryCheck::Ok);
        assert_eq!(check(&source, &source, EDITION, &[]), DirectoryCheck::Same);
        assert_eq!(check(&source, Path::new(""), EDITION, &[]), DirectoryCheck::Invalid);
        assert_eq!(check(&source, Path::new(r"\\server\share"), EDITION, &[]), DirectoryCheck::Network);
        assert_eq!(check(&source, &source.join("Enhanced/ClientProfiles/Main"), EDITION, &[]), DirectoryCheck::Overlap);
        let game = dir.path().join("game");
        fs::create_dir_all(game.join("saves")).unwrap();
        assert_eq!(check(&source, &game.join("saves"), EDITION, std::slice::from_ref(&game)), DirectoryCheck::Overlap);

        let used = dir.path().join("used");
        saves(&used);
        assert_eq!(check(&source, &used, EDITION, &[]), DirectoryCheck::HasData);

        let occupied = dir.path().join("occupied");
        write(&occupied.join("Backups/x.txt"), "not ours");
        assert_eq!(check(&source, &occupied, GameEdition::Legacy, &[]), DirectoryCheck::Occupied);

        let unfinished = dir.path().join("unfinished");
        write(&unfinished.join("Enhanced").join(MARKER), "note");
        assert_eq!(check(&source, &unfinished, EDITION, &[]), DirectoryCheck::Unfinished);
    }

    #[test]
    fn copy_moves_everything_but_extracted_mods_and_marks_it_unfinished() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old");
        saves(&source);
        let target = dir.path().join("new");
        fs::create_dir_all(&target).unwrap();
        let token = CancellationToken::new();
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = reports.clone();
        copy(&source, &target, EDITION, Some(Arc::new(move |v| sink.lock().unwrap().push(v))), &token).unwrap();
        assert_eq!(fs::read_to_string(target.join("Enhanced/ClientProfiles/Main/game.db")).unwrap(), "game");
        assert!(!target.join("Enhanced/ClientProfiles/Main/ExtractedMods").exists());
        assert!(target.join("Enhanced/Backups/2026-01-01/game.db").exists());
        assert!(marker_of(&target, EDITION).is_file());
        assert_eq!(reports.lock().unwrap().last().copied(), Some(1.0));
        assert_eq!(measure(&source, EDITION, None).unwrap(), measure(&target, EDITION, None).unwrap());
        // The copy is not in use yet: a new check sees the leftover.
        assert_eq!(check(&source, &target, EDITION, &[]), DirectoryCheck::Unfinished);

        // The next start removes the old folders and the note.
        let message = finish_cleanup(&source.display().to_string(), &target, EDITION).unwrap();
        assert!(message.contains("removed"), "{message}");
        assert!(!source.join("Enhanced/ClientProfiles").exists());
        assert!(!marker_of(&target, EDITION).exists());
        assert!(target.join("Enhanced/ClientProfiles/Main/game.db").exists());
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old");
        saves(&source);
        let target = dir.path().join("new");
        fs::create_dir_all(&target).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        assert!(matches!(copy(&source, &target, EDITION, None, &token), Err(MoveError::Cancelled)));
        assert!(!target.join("Enhanced").exists());
        assert!(source.join("Enhanced/ClientProfiles/Main/game.db").exists());
    }

    #[test]
    fn cleanup_keeps_the_old_saves_when_the_new_place_holds_less_or_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        saves(&old);
        let current = dir.path().join("current");
        write(&current.join("Enhanced/Modlists/List.json"), "{}");
        let message = finish_cleanup(&old.display().to_string(), &current, EDITION).unwrap();
        assert!(message.contains("holds less"), "{message}");
        assert!(old.join("Enhanced/ClientProfiles/Main/game.db").exists());

        assert!(finish_cleanup(&old.display().to_string(), &dir.path().join("unplugged"), EDITION).is_none());
        assert!(finish_cleanup("", &current, EDITION).is_none());
    }

    #[test]
    fn map_path_follows_the_moved_folders() {
        // Absolute on every platform (a path starting with "/" gets the current drive on Windows).
        let root = if cfg!(windows) { PathBuf::from(r"C:\data") } else { PathBuf::from("/data") };
        let (source, target) = (root.join("old"), root.join("new"));
        let save = source.join("Enhanced").join("ServerProfiles").join("Server");
        assert_eq!(
            map_path(&save, &source, &target, EDITION),
            Some(target.join("Enhanced").join("ServerProfiles").join("Server"))
        );
        assert_eq!(map_path(&root.join("elsewhere"), &source, &target, EDITION), None);
    }

    #[cfg(unix)]
    #[test]
    fn links_in_the_saves_are_found_and_refused() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old");
        saves(&source);
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, source.join("Enhanced/ServerProfiles/Linked")).unwrap();
        let token = CancellationToken::new();
        let links = find_links(&source, EDITION, &token).unwrap();
        assert_eq!(links, vec![Path::new("Enhanced").join("ServerProfiles").join("Linked")]);
        let target = dir.path().join("new");
        fs::create_dir_all(&target).unwrap();
        assert!(matches!(copy(&source, &target, EDITION, None, &token), Err(MoveError::Failed(_))));
    }
}
