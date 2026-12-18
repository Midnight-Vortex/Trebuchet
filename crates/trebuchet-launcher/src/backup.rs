//! Backups of server saves (port of `Services/BackupManager.cs`): the DSL style backup after a shutdown (databases,
//! log, INI files, lists in `<target>/<day>/<time>`) and the zip of a whole save used by the sequence action.

use crate::util::expand_environment_variables;
use chrono::{DateTime, Local, NaiveDateTime, TimeDelta, Utc};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;
use trebuchet_core::constants::FILE_GAME_LOG;
use trebuchet_data::{AppPaths, ServerProfile};

/// Errors of a backup.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("Failed to perform backup: {0}")]
    Zip(String),
    #[error("Invalid profile for server instance {0}")]
    InvalidProfile(i32),
}

/// `IsBackedUpDatabase` (DSL 1.9.0): any game database except the game's own copies whose name contains "backup" or
/// "upgrade_tags".
pub fn is_backed_up_database(file_name: &str) -> bool {
    let lower = file_name.to_lowercase();
    lower.ends_with(".db") && !lower.contains("backup") && !lower.contains("upgrade_tags")
}

/// Only for optional or transient paths, never the source root or a write.
fn if_present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

fn regular_file_exists(path: &Path) -> io::Result<bool> {
    match if_present(fs::metadata(path))? {
        None => Ok(false),
        Some(meta) if meta.is_file() => Ok(true),
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// `GetShutdownBackupFiles`: the files of a save (its `Saved` folder) that a shutdown backup takes, with their path
/// relative to the save: every backed up `*.db` with its `-wal`/`-shm` files, `Logs/ConanSandbox.log`, the three
/// server INI files, `blacklist.txt` and `whitelist.txt`.
pub fn shutdown_backup_files(saved_folder: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut files = Vec::new();
    let mut databases = Vec::new();
    for entry in fs::read_dir(saved_folder)? {
        let Some(entry) = if_present(entry)? else { continue };
        if entry.file_name().to_str().is_some_and(is_backed_up_database) && regular_file_exists(&entry.path())? {
            databases.push(entry.path());
        }
    }
    databases.sort();
    for database in databases {
        let Some(name) = database.file_name().map(PathBuf::from) else { continue };
        files.push((database.clone(), name.clone()));
        // SQLite write-ahead files hold data not yet merged into the database.
        for suffix in ["-wal", "-shm"] {
            let mut companion = database.clone().into_os_string();
            companion.push(suffix);
            let companion = PathBuf::from(companion);
            if regular_file_exists(&companion)? {
                let mut relative = name.clone().into_os_string();
                relative.push(suffix);
                files.push((companion, PathBuf::from(relative)));
            }
        }
    }
    let candidates = [
        Path::new("Logs").join(FILE_GAME_LOG),
        Path::new("Config").join("WindowsServer").join("Game.ini"),
        Path::new("Config").join("WindowsServer").join("Engine.ini"),
        Path::new("Config").join("WindowsServer").join("ServerSettings.ini"),
        PathBuf::from("blacklist.txt"),
        PathBuf::from("whitelist.txt"),
    ];
    for relative in candidates {
        let path = saved_folder.join(&relative);
        if regular_file_exists(&path)? {
            files.push((path, relative));
        }
    }
    Ok(files)
}

/// `TrimDayFolders`: keeps the newest `keep` day folders (`yyyy-MM-dd`) of `root`; other folders are left alone and
/// a folder in use stays until the next backup.
pub fn trim_day_folders(root: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let mut days: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            is_day_folder(&name).then(|| (name, entry.path()))
        })
        .collect();
    days.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, folder) in days.into_iter().skip(keep) {
        let _ = fs::remove_dir_all(folder);
    }
}

fn is_day_folder(name: &str) -> bool {
    name.len() == 10 && chrono::NaiveDate::parse_from_str(name, "%Y-%m-%d").is_ok()
}

/// The backup folder of the edition (`GetBackupDirectory`), created when missing.
pub fn backup_directory(paths: &AppPaths) -> io::Result<PathBuf> {
    let directory = paths.backup_directory();
    fs::create_dir_all(&directory)?;
    Ok(directory)
}

fn reserve_backup_folder(root: &Path, now: NaiveDateTime) -> io::Result<PathBuf> {
    let day = root.join(now.format("%Y-%m-%d").to_string());
    fs::create_dir_all(&day)?;
    let time = now.format("%H-%M-%S").to_string();
    let mut target = day.join(&time);
    let mut suffix = 2_u64;
    loop {
        match fs::create_dir(&target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                target = day.join(format!("{time}-{suffix}"));
                suffix += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// `PerformShutdownBackup`: copies the files of [`shutdown_backup_files`] of the save to
/// `<BackupDirectory or <backups>/Server.<name>>/<yyyy-MM-dd>/<HH-mm-ss>` (local time `now`; `backups` is the backup
/// folder of the edition, [`AppPaths::backup_directory`]). Collisions get `-2`, `-3`, etc. A failed backup is removed.
/// With the limit on, only the newest day folders are kept. Returns the target folder.
pub fn perform_shutdown_backup(
    backups: &Path,
    name: &str,
    profile: &ServerProfile,
    profile_folder: &Path,
    now: NaiveDateTime,
) -> io::Result<PathBuf> {
    let root = if profile.backup_directory.trim().is_empty() {
        backups.join(format!("Server.{name}"))
    } else {
        PathBuf::from(expand_environment_variables(profile.backup_directory.trim()))
    };
    let files = shutdown_backup_files(profile_folder)?;
    let target = reserve_backup_folder(&root, now)?;
    let copied = (|| -> io::Result<()> {
        for (source, relative) in files {
            let destination = target.join(relative);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Err(e) = fs::copy(&source, &destination) {
                if e.kind() != io::ErrorKind::NotFound || source.try_exists()? {
                    return Err(e);
                }
                if_present(fs::remove_file(&destination))?;
            }
        }
        Ok(())
    })();
    if let Err(error) = copied {
        // A half copied backup looks complete later: remove it.
        let _ = fs::remove_dir_all(&target);
        return Err(error);
    }
    if profile.backup_limit_enabled && profile.backup_limit_days > 0 {
        trim_day_folders(&root, usize::try_from(profile.backup_limit_days).unwrap_or(usize::MAX));
    }
    Ok(target)
}

/// `PerformServerBackup(reference, maxAge)` and `PerformClientBackup`: a zip of the whole save folder at
/// `<backups>/<prefix>.<unix time>.zip`, written as `.tmp` and renamed; then zips of the prefix older than `max_age`
/// are deleted. An existing zip of the same second is kept as it is. `zstd` packs it with Zstandard (level 3) instead of
/// Deflate: about twice as fast and a quarter smaller, but the Windows Explorer cannot open it.
pub fn perform_zip_backup(
    backup_folder: &Path,
    save_folder: &Path,
    prefix: &str,
    max_age: TimeDelta,
    now: DateTime<Utc>,
    zstd: bool,
) -> Result<PathBuf, BackupError> {
    let options = ZipOptions { zstd, cancel: &CancellationToken::new(), progress: &mut |_| {} };
    perform_zip_backup_with(backup_folder, save_folder, prefix, max_age, now, options)
}

pub(crate) struct ZipOptions<'a> {
    pub zstd: bool,
    pub cancel: &'a CancellationToken,
    /// Total source bytes copied so far.
    pub progress: &'a mut dyn FnMut(u64),
}

fn check_cancel(cancel: &CancellationToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}

pub(crate) fn perform_zip_backup_with(
    backup_folder: &Path,
    save_folder: &Path,
    prefix: &str,
    max_age: TimeDelta,
    now: DateTime<Utc>,
    options: ZipOptions<'_>,
) -> Result<PathBuf, BackupError> {
    let cancel = options.cancel;
    check_cancel(cancel)?;
    fs::create_dir_all(backup_folder)?;
    let file = backup_folder.join(format!("{prefix}.{}.zip", now.timestamp()));
    if regular_file_exists(&file)? {
        return Ok(file);
    }
    let mut temporary = file.clone().into_os_string();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let output = File::create_new(&temporary)?;
    // The writer must be closed before renaming or removing its file on Windows.
    if let Err(error) = write_zip(save_folder, output, options)
        .and_then(|()| check_cancel(cancel))
        .and_then(|()| fs::rename(&temporary, &file))
    {
        if let Err(cleanup) = if_present(fs::remove_file(&temporary)) {
            tracing::error!(path = %temporary.display(), %cleanup);
        }
        return Err(BackupError::Zip(error.to_string()));
    }
    // Old backups go only once a new one exists, and never fail the new one.
    check_cancel(cancel)?;
    delete_old_backups(backup_folder, prefix, max_age, now);
    Ok(file)
}

/// `DeleteOldBackup`: only this profile's zips with a single numeric timestamp.
fn delete_old_backups(folder: &Path, prefix: &str, max_age: TimeDelta, now: DateTime<Utc>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let max_date = now - max_age;
    let start = format!("{prefix}.");
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let stamp = name.to_str().and_then(|n| n.strip_prefix(&start)).and_then(|n| n.strip_suffix(".zip"));
        if !stamp.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        let written = entry.metadata().and_then(|m| m.modified()).map(DateTime::<Utc>::from);
        if written.is_ok_and(|written| written <= max_date) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn zip_entries(folder: &Path, cancel: &CancellationToken) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut pending = vec![folder.to_path_buf()];
    let mut entries = Vec::new();
    while let Some(current) = pending.pop() {
        check_cancel(cancel)?;
        let listing = if current == folder {
            fs::read_dir(&current)?
        } else {
            let Some(listing) = if_present(fs::read_dir(&current))? else { continue };
            listing
        };
        let mut children = Vec::new();
        for entry in listing {
            check_cancel(cancel)?;
            if let Some(entry) = if_present(entry)? {
                children.push(entry.path());
            }
        }
        children.sort();
        if children.is_empty() && current != folder {
            entries.push((current.clone(), true));
        }
        for child in children {
            check_cancel(cancel)?;
            let Some(metadata) = if_present(fs::symlink_metadata(&child))? else { continue };
            if metadata.is_dir() {
                pending.push(child);
            } else if metadata.is_file() || if_present(fs::metadata(&child))?.is_some_and(|m| m.is_file()) {
                entries.push((child, false));
            }
        }
    }
    Ok(entries)
}

/// `ZipFile.CreateFromDirectory`: every file with its path relative to `folder` (`/` separators), empty folders as
/// folder entries, deflated (or packed with Zstandard).
fn write_zip(folder: &Path, file: File, run: ZipOptions<'_>) -> io::Result<()> {
    use zip::write::SimpleFileOptions;
    let entries = zip_entries(folder, run.cancel)?;
    let mut writer = zip::ZipWriter::new(BufWriter::new(file));
    let mut buffer = vec![0; 128 * 1024];
    let mut copied = 0;
    for (path, is_dir) in entries {
        check_cancel(run.cancel)?;
        let relative = path.strip_prefix(folder).map_err(io::Error::other)?;
        let name = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let Some(metadata) = if_present(fs::metadata(&path))? else { continue };
        let modified = metadata.modified().ok();
        let mut options = if run.zstd {
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Zstd).compression_level(Some(3))
        } else {
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
        };
        if let Some(time) = modified.map(|time| DateTime::<Local>::from(time).naive_local()).and_then(|local| {
            use chrono::{Datelike, Timelike};
            zip::DateTime::from_date_and_time(
                u16::try_from(local.year()).ok()?,
                u8::try_from(local.month()).ok()?,
                u8::try_from(local.day()).ok()?,
                u8::try_from(local.hour()).ok()?,
                u8::try_from(local.minute()).ok()?,
                u8::try_from(local.second()).ok()?,
            )
            .ok()
        }) {
            options = options.last_modified_time(time);
        }
        if is_dir {
            writer.add_directory(format!("{name}/"), options).map_err(io::Error::other)?;
            continue;
        }
        let Some(mut reader) = if_present(File::open(&path))? else { continue };
        let size = metadata.len();
        writer.start_file(name, options.large_file(size >= u64::from(u32::MAX))).map_err(io::Error::other)?;
        loop {
            check_cancel(run.cancel)?;
            let Some(read) = if_present(reader.read(&mut buffer))? else {
                writer.abort_file().map_err(io::Error::other)?;
                break;
            };
            if read == 0 {
                break;
            }
            writer.write_all(&buffer[..read])?;
            copied += read as u64;
            (run.progress)(copied);
        }
    }
    check_cancel(run.cancel)?;
    writer.finish().map_err(io::Error::other)?.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use trebuchet_core::GameEdition;

    /// ServerStabilityChecks: database rules.
    #[test]
    fn database_rules() {
        assert!(
            is_backed_up_database("game.db")
                && is_backed_up_database("DLC_Siptah.db")
                && is_backed_up_database("game_0.db")
        );
        assert!(
            !is_backed_up_database("game_0_backup_1.db") && !is_backed_up_database("game_0_upgrade_tags_%d30_1.db")
        );
        assert!(!is_backed_up_database("game.db-wal"));
    }

    /// ServerStabilityChecks: file set and day folder limit.
    #[test]
    fn shutdown_backup_file_set_and_day_limit() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path();
        fs::create_dir_all(saved.join("Logs")).unwrap();
        fs::create_dir_all(saved.join("Config").join("WindowsServer")).unwrap();
        for file in [
            PathBuf::from("game_0.db"),
            PathBuf::from("game_0.db-wal"),
            PathBuf::from("game_0_backup_1.db"),
            PathBuf::from("blacklist.txt"),
            Path::new("Logs").join("ConanSandbox.log"),
            Path::new("Config").join("WindowsServer").join("Engine.ini"),
            Path::new("Config").join("WindowsServer").join("Game.ini"),
        ] {
            fs::write(saved.join(file), "x").unwrap();
        }
        let files: Vec<PathBuf> =
            shutdown_backup_files(saved).unwrap().into_iter().map(|(_, relative)| relative).collect();
        assert!(files.contains(&PathBuf::from("game_0.db")) && files.contains(&PathBuf::from("game_0.db-wal")));
        assert!(!files.contains(&PathBuf::from("game_0_backup_1.db")));
        assert!(
            files.contains(&PathBuf::from("blacklist.txt"))
                && files.contains(&Path::new("Logs").join("ConanSandbox.log"))
        );
        assert_eq!(files.len(), 6);

        let root = saved.join("backups");
        for day in ["2026-10-01", "2026-10-02", "2026-10-03", "not-a-day"] {
            fs::create_dir_all(root.join(day)).unwrap();
        }
        trim_day_folders(&root, 2);
        assert!(
            !root.join("2026-10-01").exists() && root.join("2026-10-03").exists() && root.join("not-a-day").exists()
        );
    }

    #[test]
    fn shutdown_backup_into_day_and_time_folders() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(GameEdition::Enhanced, "", "", dir.path().join("docs"), dir.path().join("data"));
        let saved = dir.path().join("save");
        fs::create_dir_all(&saved).unwrap();
        fs::write(saved.join("game.db"), "db").unwrap();
        let now = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(13, 4, 5).unwrap();
        let mut profile = ServerProfile::default();
        let backups = paths.backup_directory();
        let target = perform_shutdown_backup(&backups, "Main", &profile, &saved, now).unwrap();
        assert_eq!(
            target,
            dir.path()
                .join("docs")
                .join("Enhanced")
                .join("Backups")
                .join("Server.Main")
                .join("2026-11-30")
                .join("13-04-05")
        );
        assert_eq!(fs::read_to_string(target.join("game.db")).unwrap(), "db");

        profile.backup_directory = dir.path().join("own").to_string_lossy().into_owned();
        profile.backup_limit_enabled = true;
        profile.backup_limit_days = 1;
        perform_shutdown_backup(&backups, "Main", &profile, &saved, now).unwrap();
        let next_day = now + TimeDelta::days(1);
        let target = perform_shutdown_backup(&backups, "Main", &profile, &saved, next_day).unwrap();
        assert!(target.starts_with(dir.path().join("own").join("2026-12-01")));
        assert!(!dir.path().join("own").join("2026-11-30").exists(), "only the newest day is kept");
    }

    #[test]
    fn shutdown_backup_reserves_each_time_folder() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("save");
        fs::create_dir(&saved).unwrap();
        let profile = ServerProfile {
            backup_directory: dir.path().join("shared").to_string_lossy().into_owned(),
            ..Default::default()
        };
        let now = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(13, 4, 5).unwrap();
        for (profile_name, time) in [("Main", "13-04-05"), ("Main.Test", "13-04-05-2"), ("Main", "13-04-05-3")] {
            fs::write(saved.join("game.db"), time).unwrap();
            let target = perform_shutdown_backup(dir.path(), profile_name, &profile, &saved, now).unwrap();
            assert_eq!(target.file_name().unwrap(), time);
        }
        for time in ["13-04-05", "13-04-05-2", "13-04-05-3"] {
            let db = dir.path().join("shared/2026-11-30").join(time).join("game.db");
            assert_eq!(fs::read_to_string(db).unwrap(), time);
        }
    }

    #[test]
    fn shutdown_backup_rejects_missing_source_and_keeps_old_days() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Server.Main/2026-11-29");
        fs::create_dir_all(&old).unwrap();
        let profile = ServerProfile { backup_limit_enabled: true, backup_limit_days: 1, ..Default::default() };
        let now = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(13, 4, 5).unwrap();
        let result = perform_shutdown_backup(dir.path(), "Main", &profile, &dir.path().join("missing"), now);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(old.exists());
        assert!(!dir.path().join("Server.Main/2026-11-30/13-04-05").exists());
    }

    #[test]
    fn shutdown_backup_rejects_invalid_optional_file_path() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("save");
        fs::create_dir(&saved).unwrap();
        fs::create_dir(saved.join("whitelist.txt")).unwrap();
        let result =
            perform_shutdown_backup(dir.path(), "Main", &ServerProfile::default(), &saved, Utc::now().naive_utc());
        assert!(result.is_err());
    }

    #[test]
    fn zip_backups_replace_old_ones() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        fs::create_dir_all(save.join("Config").join("Empty")).unwrap();
        fs::write(save.join("game.db"), "db").unwrap();
        fs::write(save.join("Config").join("Game.ini"), "ini").unwrap();
        let backups = dir.path().join("Backups");
        fs::create_dir_all(&backups).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
        let keep = [
            "Server.Other.1.zip",
            "Server.Main.Test.1.zip",
            "Server.Main.1.2.zip",
            "Server.Main..zip",
            "Server.Main.-1.zip",
            "Server.Main.old.zip",
            "Server.Main.1.zip.tmp",
        ];
        for name in std::iter::once("Server.Main.1.zip").chain(keep) {
            fs::write(backups.join(name), "old").unwrap();
            File::options().write(true).open(backups.join(name)).unwrap().set_modified(old).unwrap();
        }
        let now = Utc::now();
        let zip = perform_zip_backup(&backups, &save, "Server.Main", TimeDelta::days(1), now, false).unwrap();
        assert_eq!(zip, backups.join(format!("Server.Main.{}.zip", now.timestamp())));
        assert!(!backups.join("Server.Main.1.zip").exists(), "old backups of the save are deleted");
        for name in keep {
            assert!(backups.join(name).exists(), "{name}");
        }
        let mut archive = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        let mut names: Vec<String> =
            (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["Config/Empty/", "Config/Game.ini", "game.db"]);
        assert!(!backups.join(format!("Server.Main.{}.zip.tmp", now.timestamp())).exists());
    }

    #[test]
    fn zip_only_prunes_after_a_new_archive_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("missing");
        let old = dir.path().join("Server.Main.1.zip");
        fs::write(&old, "old").unwrap();
        let now = Utc::now() + TimeDelta::days(2);
        let backup = || perform_zip_backup(dir.path(), &save, "Server.Main", TimeDelta::days(1), now, false);
        assert!(backup().is_err());
        assert!(old.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        let existing = dir.path().join(format!("Server.Main.{}.zip", now.timestamp()));
        fs::write(&existing, "existing").unwrap();
        assert_eq!(backup().unwrap(), existing);
        assert_eq!(fs::read_to_string(existing).unwrap(), "existing");
        assert!(old.exists());
    }

    #[test]
    fn zip_cancellation_between_blocks_removes_temporary_and_keeps_old_backup() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        fs::create_dir(&save).unwrap();
        fs::write(save.join("game.db"), vec![1; 1024 * 1024]).unwrap();
        let old = dir.path().join("Server.Main.1.zip");
        fs::write(&old, "old").unwrap();
        let now = Utc::now() + TimeDelta::days(2);
        for zstd in [false, true] {
            let cancel = CancellationToken::new();
            let mut copied = 0;
            let options = ZipOptions {
                zstd,
                cancel: &cancel,
                progress: &mut |bytes| {
                    copied = bytes;
                    cancel.cancel();
                },
            };
            let result = perform_zip_backup_with(dir.path(), &save, "Server.Main", TimeDelta::days(1), now, options);
            assert!(result.is_err());
            assert!(copied > 0 && copied < 1024 * 1024);
            assert!(old.exists());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn zip_skips_files_that_disappear_after_enumeration() {
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("save");
        fs::create_dir(&saved).unwrap();
        fs::write(saved.join("a.db"), "keep").unwrap();
        let transient = saved.join("b.log");
        fs::write(&transient, "gone").unwrap();
        let options = ZipOptions {
            zstd: false,
            cancel: &CancellationToken::new(),
            progress: &mut |_| fs::remove_file(&transient).unwrap(),
        };
        let path =
            perform_zip_backup_with(dir.path(), &saved, "Main", TimeDelta::days(1), Utc::now(), options).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        assert_eq!(archive.len(), 1);
        assert_eq!(archive.by_index(0).unwrap().name().unwrap(), "a.db");
    }

    #[test]
    fn zip_backup_never_overwrites_another_writers_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        fs::create_dir(&save).unwrap();
        let now = Utc::now();
        let temporary = dir.path().join(format!("Server.Main.{}.zip.tmp", now.timestamp()));
        fs::write(&temporary, "busy").unwrap();
        assert!(perform_zip_backup(dir.path(), &save, "Server.Main", TimeDelta::days(1), now, false).is_err());
        assert_eq!(fs::read_to_string(temporary).unwrap(), "busy");
    }

    #[cfg(windows)]
    #[test]
    fn locked_source_fails_both_backups_without_pruning() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("save");
        fs::create_dir(&saved).unwrap();
        let db = saved.join("game.db");
        fs::write(&db, "locked").unwrap();
        let _lock = File::options().read(true).share_mode(0).open(db).unwrap();
        let old_day = dir.path().join("Server.Main/2020-01-01");
        fs::create_dir_all(&old_day).unwrap();
        let old_zip = dir.path().join("Server.Main.1.zip");
        fs::write(&old_zip, "old").unwrap();
        let now = Utc::now() + TimeDelta::days(2);
        let profile = ServerProfile { backup_limit_enabled: true, backup_limit_days: 1, ..Default::default() };
        assert!(perform_shutdown_backup(dir.path(), "Main", &profile, &saved, now.naive_utc()).is_err());
        assert!(old_day.exists());
        assert!(perform_zip_backup(dir.path(), &saved, "Server.Main", TimeDelta::days(1), now, false).is_err());
        assert!(old_zip.exists());
        assert!(!dir.path().join(format!("Server.Main.{}.zip.tmp", now.timestamp())).exists());
        assert!(!dir.path().join(format!("Server.Main.{}.zip", now.timestamp())).exists());
    }

    #[test]
    fn zip_backups_can_be_packed_with_zstandard() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        fs::create_dir_all(&save).unwrap();
        let data = "row of the game database ".repeat(4000);
        fs::write(save.join("game.db"), &data).unwrap();
        let backups = dir.path().join("Backups");
        let zip = perform_zip_backup(&backups, &save, "Server.Main", TimeDelta::days(1), Utc::now(), true).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        let mut entry = archive.by_name("game.db").unwrap();
        assert_eq!(entry.compression(), zip::CompressionMethod::Zstd);
        assert!(entry.compressed_size() < entry.size() / 10);
        let mut read = String::new();
        io::Read::read_to_string(&mut entry, &mut read).unwrap();
        assert_eq!(read, data);
    }
}
