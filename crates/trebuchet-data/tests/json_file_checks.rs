//! Port of `Tests/ConsoleHotkeyChecks/JsonFileChecks.cs`: crash safe saves, and damaged files load as backup or
//! defaults instead of failing; well formed JSON of another version is left untouched.

use std::fs;
use std::path::Path;
use trebuchet_data::json::{BACKUP_SUFFIX, CORRUPT_SUFFIX, TEMP_SUFFIX, load_file, save_file, side_path};
use trebuchet_data::{ClientProfile, Config, ProfileStore};

fn damaged(root: &Path) -> usize {
    let prefix = format!("Config.json{CORRUPT_SUFFIX}");
    fs::read_dir(root)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(&prefix))
        .count()
}

#[test]
fn json_file_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("Config.json");
    let temp = side_path(&path, TEMP_SUFFIX);
    let backup = side_path(&path, BACKUP_SUFFIX);

    let mut config = Config { server_instance_count: 3, ..Config::default() };
    save_file(&path, &config).unwrap();
    assert!(path.exists() && !temp.exists(), "Save leaves no temporary file");
    assert_eq!(load_file::<Config>(&path).unwrap().server_instance_count, 3, "Saved settings load back");

    // A temporary file left by a crash during an earlier save does not stop the next one.
    fs::write(&temp, "{ half").unwrap();
    config.server_instance_count = 4;
    save_file(&path, &config).unwrap();
    assert!(
        !temp.exists() && load_file::<Config>(&path).unwrap().server_instance_count == 4,
        "Save replaces a leftover temporary file"
    );
    assert!(
        backup.exists() && load_file::<Config>(&backup).unwrap().server_instance_count == 3,
        "Save keeps the previous version as backup"
    );

    // Cut short by a crash or a full disk: the last good version is used and the damaged file kept.
    let json = fs::read_to_string(&path).unwrap();
    fs::write(&path, &json[..json.len() / 2]).unwrap();
    let restored = load_file::<Config>(&path).unwrap();
    assert_eq!(restored.server_instance_count, 3, "Damaged settings load from the backup");
    assert_eq!(damaged(root), 1, "Damaged settings are kept aside for inspection");
    assert_eq!(
        load_file::<Config>(&path).unwrap().server_instance_count,
        3,
        "The repaired settings file is written back"
    );

    // Empty file without a usable backup: defaults instead of an error.
    fs::remove_file(&backup).unwrap();
    fs::write(&path, "").unwrap();
    let defaults = load_file::<Config>(&path).unwrap();
    assert!(
        defaults.server_instance_count == Config::SERVER_INSTANCE_COUNT_DEFAULT && path.exists(),
        "Empty settings load as defaults"
    );
    fs::write(&path, "null").unwrap();
    fs::write(&backup, "not json").unwrap();
    assert_eq!(
        load_file::<Config>(&path).unwrap().server_instance_count,
        Config::SERVER_INSTANCE_COUNT_DEFAULT,
        "Settings without data and a damaged backup load as defaults"
    );

    // Well formed JSON that does not fit (e.g. written by a newer version) is no damage: the load fails and the file
    // stays as it is.
    let newer = "{ \"ServerInstanceCount\": \"three\" }";
    fs::write(&path, newer).unwrap();
    let before = damaged(root);
    assert!(load_file::<Config>(&path).is_err());
    assert!(
        fs::read_to_string(&path).unwrap() == newer && damaged(root) == before,
        "Valid json of another version is left untouched"
    );

    // Profiles share the same load path: a damaged one must not crash the profile lists.
    let profiles = ProfileStore::<trebuchet_data::ModListProfile>::new(root);
    let profile_path = root.join("Profile.json");
    fs::write(&profile_path, "{\"ConsoleHotkey\": \"F1").unwrap();
    let profile = load_file::<ClientProfile>(&profile_path).unwrap();
    assert!(
        profile.console_hotkey == ClientProfile::CONSOLE_HOTKEY_DEFAULT && profile_path.exists(),
        "Damaged profile loads as defaults and stays listed"
    );

    // Deleting a profile removes its backup: a new profile of the same name never loads it.
    save_file(&profile_path, &profile).unwrap();
    save_file(&profile_path, &profile).unwrap();
    assert!(side_path(&profile_path, BACKUP_SUFFIX).exists(), "Profile save keeps a backup");
    profiles.delete("Profile").unwrap();
    assert!(!side_path(&profile_path, BACKUP_SUFFIX).exists(), "Deleting a profile deletes its backup");
}

#[test]
fn unreadable_backup_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.live.json");
    // Comments are allowed by the well-formed check but not by the reader: like C#, an error and the file stays.
    let commented = "{ // edited by hand\n \"MaxDownloads\": 4 }";
    fs::write(&path, commented).unwrap();
    assert!(load_file::<Config>(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), commented);
    // A missing file gives the defaults and is not written.
    let missing = dir.path().join("missing.json");
    assert_eq!(load_file::<Config>(&missing).unwrap(), Config::default());
    assert!(!missing.exists());
    // A byte order mark is accepted.
    fs::write(&path, "\u{FEFF}{\"MaxDownloads\": 4}").unwrap();
    assert_eq!(load_file::<Config>(&path).unwrap().max_downloads, 4);
}
