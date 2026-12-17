//! Backups of server saves (port of `Services/BackupManager.cs`): the DSL style backup after a shutdown (databases,
//! log, INI files, lists in `<target>/<day>/<time>`) and the zip of a whole save used by the sequence action.

use crate::util::expand_environment_variables;
use chrono::{DateTime, Local, NaiveDateTime, TimeDelta, Utc};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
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

/// `GetShutdownBackupFiles`: the files of a save (its `Saved` folder) that a shutdown backup takes, with their path
/// relative to the save: every backed up `*.db` with its `-wal`/`-shm` files, `Logs/ConanSandbox.log`, the three
/// server INI files, `blacklist.txt` and `whitelist.txt`.
pub fn shutdown_backup_files(saved_folder: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut files = Vec::new();
    let Ok(entries) = fs::read_dir(saved_folder) else { return files };
    let mut databases: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(is_backed_up_database))
        .collect();
    databases.sort();
    for database in databases {
        let Some(name) = database.file_name().map(PathBuf::from) else { continue };
        files.push((database.clone(), name.clone()));
        // SQLite write-ahead files hold data not yet merged into the database.
        for suffix in ["-wal", "-shm"] {
            let mut companion = database.clone().into_os_string();
            companion.push(suffix);
            let companion = PathBuf::from(companion);
            if companion.is_file() {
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
        if path.is_file() {
            files.push((path, relative));
        }
    }
    files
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

/// `PerformShutdownBackup`: copies the files of [`shutdown_backup_files`] of the save to
/// `<BackupDirectory or <backups>/Server.<name>>/<yyyy-MM-dd>/<HH-mm-ss>` (local time `now`; `backups` is the backup
/// folder of the edition, [`AppPaths::backup_directory`]). A failed backup is removed. With the limit on, only the
/// newest day folders are kept. Returns the target folder.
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
    let target = root.join(now.format("%Y-%m-%d").to_string()).join(now.format("%H-%M-%S").to_string());
    fs::create_dir_all(&target)?;
    let copied = (|| -> io::Result<()> {
        for (source, relative) in shutdown_backup_files(profile_folder) {
            let destination = target.join(relative);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&source, &destination)?;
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
    fs::create_dir_all(backup_folder)?;
    let file = backup_folder.join(format!("{prefix}.{}.zip", now.timestamp()));
    if !file.exists() {
        let mut temporary = file.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        if let Err(error) = write_zip(save_folder, &temporary, zstd).and_then(|()| fs::rename(&temporary, &file)) {
            let _ = fs::remove_file(&temporary);
            return Err(BackupError::Zip(error.to_string()));
        }
    }
    // Old backups go only once a new one exists, and never fail the new one.
    delete_old_backups(backup_folder, prefix, max_age, now);
    Ok(file)
}

/// `DeleteOldBackup`: zips `<prefix>.*.zip` written at or before `now - max_age`.
fn delete_old_backups(folder: &Path, prefix: &str, max_age: TimeDelta, now: DateTime<Utc>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let max_date = now - max_age;
    let start = format!("{prefix}.");
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&start) || !name.to_lowercase().ends_with(".zip") {
            continue;
        }
        let written = entry.metadata().and_then(|m| m.modified()).map(DateTime::<Utc>::from);
        if written.is_ok_and(|written| written <= max_date) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `ZipFile.CreateFromDirectory`: every file with its path relative to `folder` (`/` separators), empty folders as
/// folder entries, deflated (or packed with Zstandard).
fn write_zip(folder: &Path, target: &Path, zstd: bool) -> io::Result<()> {
    use zip::write::SimpleFileOptions;
    let file = File::create(target)?;
    let mut writer = zip::ZipWriter::new(BufWriter::new(file));
    let mut pending = vec![folder.to_path_buf()];
    let mut entries = Vec::new();
    while let Some(current) = pending.pop() {
        let mut children: Vec<PathBuf> = fs::read_dir(&current)?.filter_map(Result::ok).map(|e| e.path()).collect();
        children.sort();
        if children.is_empty() && current != folder {
            entries.push((current.clone(), true));
        }
        for child in children {
            if fs::symlink_metadata(&child).is_ok_and(|m| m.is_dir()) {
                pending.push(child);
            } else if child.is_file() {
                entries.push((child, false));
            }
        }
    }
    for (path, is_dir) in entries {
        let relative = path.strip_prefix(folder).map_err(io::Error::other)?;
        let name = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        let mut options = if zstd {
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
        let size = fs::metadata(&path)?.len();
        writer.start_file(name, options.large_file(size >= u64::from(u32::MAX))).map_err(io::Error::other)?;
        let mut reader = BufReader::new(File::open(&path)?);
        io::copy(&mut reader, &mut writer)?;
    }
    writer.finish().map_err(io::Error::other)?;
    Ok(())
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
        let files: Vec<PathBuf> = shutdown_backup_files(saved).into_iter().map(|(_, relative)| relative).collect();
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
    fn zip_backups_replace_old_ones() {
        let dir = tempfile::tempdir().unwrap();
        let save = dir.path().join("save");
        fs::create_dir_all(save.join("Config").join("Empty")).unwrap();
        fs::write(save.join("game.db"), "db").unwrap();
        fs::write(save.join("Config").join("Game.ini"), "ini").unwrap();
        let backups = dir.path().join("Backups");
        fs::create_dir_all(&backups).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
        for name in ["Server.Main.1.zip", "Server.Other.1.zip"] {
            fs::write(backups.join(name), "old").unwrap();
            File::options().write(true).open(backups.join(name)).unwrap().set_modified(old).unwrap();
        }
        let now = Utc::now();
        let zip = perform_zip_backup(&backups, &save, "Server.Main", TimeDelta::days(1), now, false).unwrap();
        assert_eq!(zip, backups.join(format!("Server.Main.{}.zip", now.timestamp())));
        assert!(!backups.join("Server.Main.1.zip").exists(), "old backups of the save are deleted");
        assert!(backups.join("Server.Other.1.zip").exists());
        let mut archive = zip::ZipArchive::new(File::open(&zip).unwrap()).unwrap();
        let mut names: Vec<String> =
            (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["Config/Empty/", "Config/Game.ini", "game.db"]);
        assert!(!backups.join(format!("Server.Main.{}.zip.tmp", now.timestamp())).exists());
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
