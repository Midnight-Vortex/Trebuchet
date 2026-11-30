//! Upgrade from an old Trebuchet installation (port of `Operations.OnBoardingCheckTrebuchet` and
//! `Operations.OnBoardingUpgradeTrebuchet`).
//!
//! Old versions kept their settings in `Live.Config.json` next to the executable and their data in an install
//! folder (`Config.InstallPath`, `%APP_DIRECTORY%` standing for the folder of the executable). When that file is
//! found, the user is asked (GUI) and, after an elevation if needed (OS crate), the upgrade:
//!
//! 1. writes the old settings as `settings.live.json` (with `InstallPath` emptied and `ManageClient` on), atomically;
//! 2. copies `<install>\Workshop` to `<data dir>\Workshop`, then deletes it;
//! 3. copies `<install>\Live\ServerInstances` to `<data dir>\Live\ServerInstances`, then deletes it;
//! 4. copies the rest of `<install>\Live` (profiles, mod lists) to `<profile dir>\Live`, then deletes it;
//! 5. deletes `<install>\Logs` (the old logs are not kept) and `Live.Config.json`. Trebuchet then restarts.
//!
//! C# wrote the settings with a plain write after the move. Here they come first: they do not depend on the move,
//! a failed write leaves the old folders untouched, and `Live.Config.json` stays until the end, so an interrupted
//! upgrade runs again on the next start.
//!
//! When elevated, every copied folder is opened to everyone (`SetEveryoneAccess`, a hook here). A folder held by
//! another program is retried every second while the hook allows it.

use crate::dates::{format_timespan, parse_timespan};
use crate::fsutil::{is_file_locked, write_atomic};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{FOLDER_LIVE, FOLDER_SERVER_INSTANCES, FOLDER_WORKSHOP};

/// Settings file of old versions, next to the executable.
pub const LEGACY_CONFIG_FILE: &str = "Live.Config.json";
/// Placeholder of the folder of the executable in `InstallPath`.
pub const APP_DIRECTORY_PLACEHOLDER: &str = "%APP_DIRECTORY%";
/// Log folder of an old installation (deleted).
pub const LEGACY_LOGS_FOLDER: &str = "Logs";

/// Context of the upgrade lines (`ILogger<Operations>`).
const LOG_TARGET: &str = "Trebuchet.Services.Operations";

/// Failure of the upgrade.
#[derive(Debug, thiserror::Error)]
pub enum LegacyUpgradeError {
    /// `Live.Config.json` is no valid JSON.
    #[error("the old settings are no valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON is no object.
    #[error("the old settings are no JSON object")]
    NotAnObject,
    /// A setting has a value of the wrong type (System.Text.Json fails on it).
    #[error("the old setting {0} has an invalid value")]
    InvalidField(&'static str),
    /// Copying, deleting or writing failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// `Live.Config.json` in the folder of the executable.
pub fn legacy_config_path(app_dir: &Path) -> PathBuf {
    app_dir.join(LEGACY_CONFIG_FILE)
}

/// Looks for `Live.Config.json` next to the executable (`OnBoardingCheckTrebuchet`; it logs
/// "Upgrading old trebuchet" on every start, file or not).
pub fn find_legacy_config(app_dir: &Path) -> Option<PathBuf> {
    tracing::info!(target: LOG_TARGET, "Upgrading old trebuchet");
    let path = legacy_config_path(app_dir);
    path.is_file().then_some(path)
}

#[derive(Clone, Copy)]
enum Kind {
    Int,
    UInt,
    Bool,
    Str,
    StrArray,
    TimeSpan,
}

#[derive(Clone, Copy)]
enum FieldDefault {
    Int(i64),
    Bool(bool),
    Str(&'static str),
    EmptyArray,
    TimeSpan(&'static str),
}

/// The properties of `TrebuchetLib/Config.cs` in declaration order (the order System.Text.Json writes them),
/// with their types and defaults. `InstallPath` follows at the end.
const CONFIG_FIELDS: [(&str, Kind, FieldDefault); 33] = [
    ("AutoUpdateStatus", Kind::Int, FieldDefault::Int(1)),
    ("UpdateCheckFrequency", Kind::TimeSpan, FieldDefault::TimeSpan("00:05:00")),
    ("UpdateRestartCountdown", Kind::TimeSpan, FieldDefault::TimeSpan("00:15:00")),
    ("ClientPath", Kind::Str, FieldDefault::Str("")),
    ("ManageClient", Kind::Bool, FieldDefault::Bool(false)),
    ("MaxDownloads", Kind::Int, FieldDefault::Int(8)),
    ("ServerInstanceCount", Kind::Int, FieldDefault::Int(0)),
    ("VerifyAll", Kind::Bool, FieldDefault::Bool(false)),
    ("SelectedClientModlist", Kind::Str, FieldDefault::Str("")),
    ("SelectedClientProfile", Kind::Str, FieldDefault::Str("")),
    ("SelectedServerModlists", Kind::StrArray, FieldDefault::EmptyArray),
    ("SelectedServerProfiles", Kind::StrArray, FieldDefault::EmptyArray),
    ("DataDirectory", Kind::Str, FieldDefault::Str("")),
    ("ProfileDirectory", Kind::Str, FieldDefault::Str("")),
    ("ProfileDirectoryCleanup", Kind::Str, FieldDefault::Str("")),
    ("NotificationServerCrash", Kind::Str, FieldDefault::Str("Server {serverName} has crashed")),
    ("NotificationServerOnline", Kind::Str, FieldDefault::Str("Server {serverName} is now online")),
    ("NotificationServerStop", Kind::Str, FieldDefault::Str("Server Shutdown: {Reason}")),
    ("NotificationServerManualStop", Kind::Str, FieldDefault::Str("Manual shutdown requested")),
    ("NotificationServerAutomatedRestart", Kind::Str, FieldDefault::Str("Automated Restart")),
    ("NotificationServerModUpdate", Kind::Str, FieldDefault::Str("Mod update detected: {modList}")),
    ("NotificationServerServerUpdate", Kind::Str, FieldDefault::Str("Game update detected")),
    ("CellId", Kind::UInt, FieldDefault::Int(0)),
    ("NotificationServerManualRestart", Kind::Str, FieldDefault::Str("Manual restart requested")),
    (
        "NotificationExternalIpChanged",
        Kind::Str,
        FieldDefault::Str("The external IP address of {servername} changed from {old_ip} to {ip}"),
    ),
    (
        "NotificationCrashLoop",
        Kind::Str,
        FieldDefault::Str(
            "Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually.",
        ),
    ),
    (
        "NotificationModUpdateDetected",
        Kind::Str,
        FieldDefault::Str("Mod updates found: {modList}. The server restarts to install them."),
    ),
    (
        "NotificationTimedRestart",
        Kind::Str,
        FieldDefault::Str("{servername} restarts in {minutes} min. Reason: {reason}"),
    ),
    (
        "NotificationTimedStop",
        Kind::Str,
        FieldDefault::Str("{servername} shuts down in {minutes} min. Reason: {reason}"),
    ),
    (
        "NotificationCountdownCancelled",
        Kind::Str,
        FieldDefault::Str("The announced restart or shutdown of {servername} is cancelled."),
    ),
    (
        "NotificationRestartPostponed",
        Kind::Str,
        FieldDefault::Str("The restart of {servername} is postponed by {minutes} minutes."),
    ),
    ("ScriptBeforeUpdate", Kind::Str, FieldDefault::Str("")),
    ("ScriptAfterUpdate", Kind::Str, FieldDefault::Str("")),
];

fn default_value(default: FieldDefault) -> Value {
    match default {
        FieldDefault::Int(value) => Value::from(value),
        FieldDefault::Bool(value) => Value::Bool(value),
        FieldDefault::Str(value) | FieldDefault::TimeSpan(value) => Value::String(value.to_owned()),
        FieldDefault::EmptyArray => Value::Array(Vec::new()),
    }
}

/// Checks a value like System.Text.Json reads it into the property type; returns what it writes again.
fn read_value(name: &'static str, kind: Kind, value: &Value) -> Result<Value, LegacyUpgradeError> {
    let invalid = || LegacyUpgradeError::InvalidField(name);
    match kind {
        Kind::Int => value.as_i64().filter(|v| i32::try_from(*v).is_ok()).map(Value::from).ok_or_else(invalid),
        Kind::UInt => value.as_u64().filter(|v| u32::try_from(*v).is_ok()).map(Value::from).ok_or_else(invalid),
        Kind::Bool => value.as_bool().map(Value::Bool).ok_or_else(invalid),
        Kind::Str => match value {
            Value::String(_) | Value::Null => Ok(value.clone()),
            _ => Err(invalid()),
        },
        Kind::StrArray => match value {
            Value::Null => Ok(Value::Null),
            Value::Array(items) if items.iter().all(|i| i.is_string() || i.is_null()) => Ok(value.clone()),
            _ => Err(invalid()),
        },
        Kind::TimeSpan => value
            .as_str()
            .and_then(parse_timespan)
            .map(|ticks| Value::String(format_timespan(ticks)))
            .ok_or_else(invalid),
    }
}

/// The old settings converted to `settings.live.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedConfig {
    /// Contents of `settings.live.json`.
    pub settings_json: String,
    /// The old `InstallPath` (still with `%APP_DIRECTORY%`), the folder whose data is moved.
    pub install_path: String,
}

/// Converts `Live.Config.json` like the C# version: read into `Config` (property names are case sensitive,
/// unknown properties are ignored, missing ones get their default, a value of the wrong type fails), then
/// `InstallPath = ""`, `ManageClient = true`, written again with every property in declaration order (not indented).
/// `null` gives `None`: nothing to convert, the old file is deleted all the same.
pub fn convert_legacy_config(json: &str) -> Result<Option<ConvertedConfig>, LegacyUpgradeError> {
    let object: Map<String, Value> = match serde_json::from_str(json.trim_start_matches('\u{feff}'))? {
        Value::Null => return Ok(None),
        Value::Object(object) => object,
        _ => return Err(LegacyUpgradeError::NotAnObject),
    };
    let install_path = match object.get("InstallPath") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(path)) => path.clone(),
        Some(_) => return Err(LegacyUpgradeError::InvalidField("InstallPath")),
    };
    let mut settings = String::from("{");
    for (name, kind, default) in CONFIG_FIELDS {
        let value = match object.get(name) {
            None => default_value(default),
            Some(value) => read_value(name, kind, value)?,
        };
        let value = if name == "ManageClient" { Value::Bool(true) } else { value };
        if settings.len() > 1 {
            settings.push(',');
        }
        settings.push_str(&Value::String(name.to_owned()).to_string());
        settings.push(':');
        settings.push_str(&value.to_string());
    }
    // `[JsonIgnore(WhenWritingDefault)]`: the default of a string is null, so the empty path is written.
    settings.push_str(r#","InstallPath":""}"#);
    Ok(Some(ConvertedConfig { settings_json: settings, install_path }))
}

/// The old install folder: `InstallPath` with `%APP_DIRECTORY%` replaced by the folder of the executable; `None`
/// when it is empty.
pub fn resolve_install_dir(install_path: &str, app_dir: &Path) -> Option<PathBuf> {
    let app_dir = app_dir.to_string_lossy();
    let app_dir = app_dir.trim_end_matches(['/', '\\']);
    let resolved = install_path.replace(APP_DIRECTORY_PLACEHOLDER, app_dir);
    (!resolved.is_empty()).then(|| PathBuf::from(resolved))
}

/// Where the data of the old installation goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeTargets {
    /// The data directory (`AppSetup.GetCommonAppDataDirectory`: `%ProgramData%\totchinuko\trebuchet` or
    /// `Config.DataDirectory`): workshop and server instances.
    pub common_data_dir: PathBuf,
    /// The directory of saves and profiles (`AppSetup.GetDataDirectory`: `Documents\totchinuko\trebuchet` or
    /// `Config.ProfileDirectory`).
    pub profile_dir: PathBuf,
}

impl UpgradeTargets {
    /// `GetWorkshopFolder()`.
    pub fn workshop_dir(&self) -> PathBuf {
        self.common_data_dir.join(FOLDER_WORKSHOP)
    }

    /// `GetBaseInstancePath(GameEdition.Legacy)`.
    pub fn legacy_instances_dir(&self) -> PathBuf {
        self.common_data_dir.join(GameEdition::Legacy.version_folder()).join(FOLDER_SERVER_INSTANCES)
    }

    /// `<GetDataDirectory()>\Live`.
    pub fn legacy_profiles_dir(&self) -> PathBuf {
        self.profile_dir.join(FOLDER_LIVE)
    }
}

/// What a step moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeItem {
    /// `<install>\Workshop`.
    Workshop,
    /// `<install>\Live\ServerInstances`.
    ServerInstances,
    /// `<install>\Live` (profiles, mod lists).
    Data,
    /// `<install>\Logs`.
    Logs,
}

/// One step of the upgrade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpgradeStep {
    /// Copy the folder, open it to everyone when elevated, then delete the source.
    Copy {
        /// What is moved.
        item: UpgradeItem,
        /// The old folder.
        source: PathBuf,
        /// The new folder.
        destination: PathBuf,
    },
    /// Delete the folder.
    Delete {
        /// What is deleted.
        item: UpgradeItem,
        /// The folder.
        path: PathBuf,
    },
}

/// The steps for an old install folder, in the order of `OnBoardingUpgradeTrebuchet`; only folders for which
/// `exists` is true. Nothing when the install folder itself does not exist.
pub fn plan_upgrade(install_dir: &Path, targets: &UpgradeTargets, exists: &dyn Fn(&Path) -> bool) -> Vec<UpgradeStep> {
    let mut steps = Vec::new();
    if !exists(install_dir) {
        return steps;
    }
    let workshop = install_dir.join(FOLDER_WORKSHOP);
    if exists(&workshop) {
        steps.push(UpgradeStep::Copy {
            item: UpgradeItem::Workshop,
            source: workshop,
            destination: targets.workshop_dir(),
        });
    }
    let data = install_dir.join(FOLDER_LIVE);
    let instances = data.join(FOLDER_SERVER_INSTANCES);
    if exists(&instances) {
        steps.push(UpgradeStep::Copy {
            item: UpgradeItem::ServerInstances,
            source: instances,
            destination: targets.legacy_instances_dir(),
        });
    }
    if exists(&data) {
        steps.push(UpgradeStep::Copy {
            item: UpgradeItem::Data,
            source: data,
            destination: targets.legacy_profiles_dir(),
        });
    }
    let logs = install_dir.join(LEGACY_LOGS_FOLDER);
    if exists(&logs) {
        steps.push(UpgradeStep::Delete { item: UpgradeItem::Logs, path: logs });
    }
    steps
}

/// What the GUI and the OS crate add to the upgrade.
pub trait UpgradeHooks {
    /// Progress of the current step, 0 to 1 (`IProgress<double>`); 0 before each step, 1 at the end.
    fn progress(&mut self, _value: f64) {}

    /// Opens a copied folder to everyone; called only when elevated (`SetEveryoneAccess`).
    fn grant_everyone_access(&mut self, _dir: &Path) -> io::Result<()> {
        Ok(())
    }

    /// A folder to delete is held by another program (`OnBoardingSafeIO` shows a message): true waits a second and
    /// tries again, false gives up with the error.
    fn file_locked(&mut self, _path: &Path) -> bool {
        true
    }
}

/// Hooks that do nothing (and wait for locked files).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHooks;

impl UpgradeHooks for NoHooks {}

/// Runs the steps (`OnBoardingUpgradeTrebuchet`). A step whose source is gone by now is skipped.
pub fn execute_upgrade(steps: &[UpgradeStep], elevated: bool, hooks: &mut dyn UpgradeHooks) -> io::Result<()> {
    for step in steps {
        hooks.progress(0.0);
        match step {
            UpgradeStep::Copy { item, source, destination } => {
                if !source.is_dir() {
                    continue;
                }
                let what = match item {
                    UpgradeItem::Workshop => "workshop",
                    UpgradeItem::ServerInstances => "instance",
                    UpgradeItem::Data | UpgradeItem::Logs => "data",
                };
                tracing::info!(target: LOG_TARGET, "Copying {what} directory {}", source.display());
                copy_directory(source, destination, &mut |value| hooks.progress(value))?;
                if elevated {
                    hooks.grant_everyone_access(destination)?;
                }
                delete_directory(source, hooks)?;
            }
            UpgradeStep::Delete { path, .. } => {
                if !path.is_dir() {
                    continue;
                }
                tracing::info!(target: LOG_TARGET, "Deleting old logs {}", path.display());
                delete_directory(path, hooks)?;
            }
        }
    }
    hooks.progress(1.0);
    Ok(())
}

/// The whole upgrade after the user agreed (`OnBoardingCheckTrebuchet`): converts `config_path`, writes
/// `settings_path` (atomically, the old version kept as `.bak`), moves the data of the old install folder and deletes
/// `config_path`. Trebuchet restarts afterwards. `app_dir` is the folder of the executable (`%APP_DIRECTORY%`).
pub fn upgrade_from_legacy(
    config_path: &Path,
    app_dir: &Path,
    settings_path: &Path,
    targets: &UpgradeTargets,
    elevated: bool,
    hooks: &mut dyn UpgradeHooks,
) -> Result<(), LegacyUpgradeError> {
    tracing::info!(target: LOG_TARGET, "Upgrading live");
    let json = fs::read_to_string(config_path)?;
    if let Some(converted) = convert_legacy_config(&json)? {
        // Before the move: a failed write must not leave the data moved without the settings that go with it.
        if let Some(parent) = settings_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        write_atomic(settings_path, converted.settings_json.as_bytes(), true)?;
        if let Some(install_dir) = resolve_install_dir(&converted.install_path, app_dir) {
            let steps = plan_upgrade(&install_dir, targets, &|path| path.is_dir());
            execute_upgrade(&steps, elevated, hooks)?;
        }
    }
    fs::remove_file(config_path)?;
    Ok(())
}

/// Deletes a folder; while another program holds a file in it, asks the hook and tries again every second.
pub fn delete_directory(path: &Path, hooks: &mut dyn UpgradeHooks) -> io::Result<()> {
    loop {
        match fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) if is_file_locked(&error) => {
                if !hooks.file_locked(path) {
                    return Err(error);
                }
                thread::sleep(Duration::from_secs(1));
            }
            Err(error) => return Err(error),
        }
    }
}

/// True for a symbolic link or a junction (a reparse point that names another place).
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Copies a folder like `DirectoryCopy.CopyAsync` does for the upgrade: linked folders (junctions, symbolic links)
/// are not entered, files are copied with their contents and write time, empty folders stay, existing files are
/// replaced, and a linked destination is refused. Progress is the share of bytes copied.
pub fn copy_directory(source: &Path, destination: &Path, progress: &mut dyn FnMut(f64)) -> io::Result<()> {
    let mut directories = Vec::new();
    let mut files = Vec::new();
    collect_entries(source, Path::new(""), &mut directories, &mut files)?;
    let total: u64 = files.iter().map(|(_, size)| *size).sum();
    fs::create_dir_all(destination)?;
    for relative in &directories {
        let target = destination.join(relative);
        refuse_linked(&target)?;
        fs::create_dir_all(&target)?;
    }
    let mut copied = 0u64;
    for (relative, size) in &files {
        let from = source.join(relative);
        let target = destination.join(relative);
        refuse_linked(&target)?;
        fs::copy(&from, &target)?;
        if let Ok(modified) = fs::metadata(&from).and_then(|m| m.modified()) {
            let _ = fs::File::options().write(true).open(&target).and_then(|file| file.set_modified(modified));
        }
        copied += size;
        if total > 0 {
            progress(copied as f64 / total as f64);
        }
    }
    progress(1.0);
    Ok(())
}

fn refuse_linked(target: &Path) -> io::Result<()> {
    if is_link(target) {
        return Err(io::Error::other(format!("Cannot overwrite a linked destination: {}", target.display())));
    }
    Ok(())
}

fn collect_entries(
    root: &Path,
    relative: &Path,
    directories: &mut Vec<PathBuf>,
    files: &mut Vec<(PathBuf, u64)>,
) -> io::Result<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let path = entry.path();
        let child = relative.join(entry.file_name());
        let link = entry.file_type()?.is_symlink();
        // Follows a linked file to its contents; a linked folder is not entered.
        let metadata = fs::metadata(&path)?;
        if metadata.is_dir() {
            if link {
                continue;
            }
            directories.push(child.clone());
            collect_entries(root, &child, directories, files)?;
        } else {
            files.push((child, metadata.len()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const OLD_CONFIG: &str = r#"{
        "ClientPath": "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Conan Exiles",
        "InstallPath": "%APP_DIRECTORY%\\Data",
        "ManageClient": false,
        "MaxDownloads": 4,
        "ServerInstanceCount": 2,
        "SelectedServerModlists": ["pvp", null],
        "UpdateCheckFrequency": "0:10",
        "CellId": 0,
        "SomethingOld": {"nested": true},
        "maxDownloads": 99
    }"#;

    #[test]
    fn old_settings_are_converted_like_the_csharp_version() {
        let converted = convert_legacy_config(OLD_CONFIG).unwrap().unwrap();
        assert_eq!(converted.install_path, "%APP_DIRECTORY%\\Data");
        let expected = concat!(
            r#"{"AutoUpdateStatus":1,"UpdateCheckFrequency":"00:10:00","UpdateRestartCountdown":"00:15:00","#,
            r#""ClientPath":"C:\\Program Files (x86)\\Steam\\steamapps\\common\\Conan Exiles","ManageClient":true,"#,
            r#""MaxDownloads":4,"ServerInstanceCount":2,"VerifyAll":false,"SelectedClientModlist":"","#,
            r#""SelectedClientProfile":"","SelectedServerModlists":["pvp",null],"SelectedServerProfiles":[],"#,
            r#""DataDirectory":"","ProfileDirectory":"","ProfileDirectoryCleanup":"","#,
            r#""NotificationServerCrash":"Server {serverName} has crashed","#,
            r#""NotificationServerOnline":"Server {serverName} is now online","#,
            r#""NotificationServerStop":"Server Shutdown: {Reason}","#,
            r#""NotificationServerManualStop":"Manual shutdown requested","#,
            r#""NotificationServerAutomatedRestart":"Automated Restart","#,
            r#""NotificationServerModUpdate":"Mod update detected: {modList}","#,
            r#""NotificationServerServerUpdate":"Game update detected","CellId":0,"#,
            r#""NotificationServerManualRestart":"Manual restart requested","#,
            r#""NotificationExternalIpChanged":"The external IP address of {servername} changed from {old_ip} to {ip}","#,
            r#""NotificationCrashLoop":"Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually.","#,
            r#""NotificationModUpdateDetected":"Mod updates found: {modList}. The server restarts to install them.","#,
            r#""NotificationTimedRestart":"{servername} restarts in {minutes} min. Reason: {reason}","#,
            r#""NotificationTimedStop":"{servername} shuts down in {minutes} min. Reason: {reason}","#,
            r#""NotificationCountdownCancelled":"The announced restart or shutdown of {servername} is cancelled.","#,
            r#""NotificationRestartPostponed":"The restart of {servername} is postponed by {minutes} minutes.","#,
            r#""ScriptBeforeUpdate":"","ScriptAfterUpdate":"","InstallPath":""}"#
        );
        assert_eq!(converted.settings_json, expected);
        let reread: Value = serde_json::from_str(&converted.settings_json).unwrap();
        assert_eq!(reread.as_object().unwrap().len(), CONFIG_FIELDS.len() + 1);
    }

    #[test]
    fn invalid_old_settings_fail_like_system_text_json() {
        assert!(convert_legacy_config("null").unwrap().is_none());
        assert!(matches!(convert_legacy_config("not json"), Err(LegacyUpgradeError::Json(_))));
        assert!(matches!(convert_legacy_config("[]"), Err(LegacyUpgradeError::NotAnObject)));
        for (json, field) in [
            (r#"{"MaxDownloads":"4"}"#, "MaxDownloads"),
            (r#"{"MaxDownloads":4.0}"#, "MaxDownloads"),
            (r#"{"MaxDownloads":3000000000}"#, "MaxDownloads"),
            (r#"{"CellId":-1}"#, "CellId"),
            (r#"{"VerifyAll":1}"#, "VerifyAll"),
            (r#"{"ClientPath":5}"#, "ClientPath"),
            (r#"{"SelectedServerProfiles":[1]}"#, "SelectedServerProfiles"),
            (r#"{"UpdateCheckFrequency":300}"#, "UpdateCheckFrequency"),
            (r#"{"UpdateCheckFrequency":null}"#, "UpdateCheckFrequency"),
            (r#"{"InstallPath":true}"#, "InstallPath"),
        ] {
            match convert_legacy_config(json) {
                Err(LegacyUpgradeError::InvalidField(name)) => assert_eq!(name, field, "{json}"),
                other => panic!("{json} gave {other:?}"),
            }
        }
        // Nulls of strings are kept, a missing install path is empty.
        let converted = convert_legacy_config(r#"{"ClientPath":null}"#).unwrap().unwrap();
        assert!(converted.settings_json.contains(r#""ClientPath":null,"#));
        assert_eq!(converted.install_path, "");
    }

    #[test]
    fn the_install_folder_replaces_the_placeholder() {
        let app = Path::new("/opt/trebuchet/");
        assert_eq!(resolve_install_dir("%APP_DIRECTORY%/Data", app), Some(PathBuf::from("/opt/trebuchet/Data")));
        assert_eq!(resolve_install_dir("/srv/old", app), Some(PathBuf::from("/srv/old")));
        assert_eq!(resolve_install_dir("", app), None);
    }

    fn targets(root: &Path) -> UpgradeTargets {
        UpgradeTargets { common_data_dir: root.join("ProgramData"), profile_dir: root.join("Documents") }
    }

    #[test]
    fn the_plan_follows_the_csharp_order() {
        let install = Path::new("/old");
        let targets = targets(Path::new("/new"));
        let existing: HashSet<PathBuf> =
            ["/old", "/old/Workshop", "/old/Live", "/old/Live/ServerInstances", "/old/Logs"]
                .iter()
                .map(PathBuf::from)
                .collect();
        let steps = plan_upgrade(install, &targets, &|path| existing.contains(path));
        assert_eq!(
            steps,
            [
                UpgradeStep::Copy {
                    item: UpgradeItem::Workshop,
                    source: "/old/Workshop".into(),
                    destination: "/new/ProgramData/Workshop".into()
                },
                UpgradeStep::Copy {
                    item: UpgradeItem::ServerInstances,
                    source: "/old/Live/ServerInstances".into(),
                    destination: "/new/ProgramData/Live/ServerInstances".into()
                },
                UpgradeStep::Copy {
                    item: UpgradeItem::Data,
                    source: "/old/Live".into(),
                    destination: "/new/Documents/Live".into()
                },
                UpgradeStep::Delete { item: UpgradeItem::Logs, path: "/old/Logs".into() },
            ]
        );
        let only_logs: HashSet<PathBuf> = ["/old", "/old/Logs"].iter().map(PathBuf::from).collect();
        assert_eq!(plan_upgrade(install, &targets, &|p| only_logs.contains(p)).len(), 1);
        assert!(plan_upgrade(install, &targets, &|_| false).is_empty(), "no install folder, nothing to do");
    }

    #[derive(Default)]
    struct Recorder {
        progress: Vec<f64>,
        opened: Vec<PathBuf>,
        /// When set: whether this file existed at each progress report.
        watch: Option<PathBuf>,
        seen: Vec<bool>,
    }

    impl UpgradeHooks for Recorder {
        fn progress(&mut self, value: f64) {
            self.progress.push(value);
            if let Some(watch) = &self.watch {
                self.seen.push(watch.is_file());
            }
        }
        fn grant_everyone_access(&mut self, dir: &Path) -> io::Result<()> {
            self.opened.push(dir.to_path_buf());
            Ok(())
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_whole_upgrade_moves_the_data_and_converts_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let app_dir = dir.path().join("app");
        let install = app_dir.join("Data");
        write(&install.join("Workshop/440900/123456/mod.pak"), "pak");
        write(&install.join("Live/ServerInstances/Instance_0/buildid"), "42");
        fs::create_dir_all(install.join("Live/ServerInstances/Instance_0/Empty")).unwrap();
        write(&install.join("Live/ClientProfiles/Default/profile.json"), "{}");
        write(&install.join("Live/Modlists/pvp.json"), "[]");
        write(&install.join("Logs/old.log"), "log");
        let config = app_dir.join(LEGACY_CONFIG_FILE);
        write(&config, OLD_CONFIG.replace("%APP_DIRECTORY%\\\\Data", "%APP_DIRECTORY%/Data").as_str());
        let settings = dir.path().join("config").join("settings.live.json");
        let targets = targets(dir.path());

        assert_eq!(find_legacy_config(&app_dir), Some(config.clone()));
        let mut hooks = Recorder::default();
        upgrade_from_legacy(&config, &app_dir, &settings, &targets, true, &mut hooks).unwrap();

        let read = |path: PathBuf| fs::read_to_string(path).unwrap();
        assert_eq!(read(targets.workshop_dir().join("440900/123456/mod.pak")), "pak");
        assert_eq!(read(targets.legacy_instances_dir().join("Instance_0/buildid")), "42");
        assert!(targets.legacy_instances_dir().join("Instance_0/Empty").is_dir(), "empty folders survive");
        assert_eq!(read(targets.legacy_profiles_dir().join("ClientProfiles/Default/profile.json")), "{}");
        assert_eq!(read(targets.legacy_profiles_dir().join("Modlists/pvp.json")), "[]");
        assert!(
            !targets.legacy_profiles_dir().join(FOLDER_SERVER_INSTANCES).exists(),
            "instances are not copied twice"
        );
        assert!(!install.join("Workshop").exists() && !install.join("Live").exists() && !install.join("Logs").exists());
        assert!(!config.exists(), "the old settings file is deleted");
        let written: Value = serde_json::from_str(&read(settings)).unwrap();
        assert_eq!(written["ManageClient"], true);
        assert_eq!(written["InstallPath"], "");
        assert_eq!(written["MaxDownloads"], 4);
        assert_eq!(
            hooks.opened,
            [targets.workshop_dir(), targets.legacy_instances_dir(), targets.legacy_profiles_dir()]
        );
        assert_eq!(hooks.progress.first(), Some(&0.0));
        assert_eq!(hooks.progress.last(), Some(&1.0));
        assert!(find_legacy_config(&app_dir).is_none());
    }

    #[test]
    fn without_install_folder_only_the_settings_are_converted() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(LEGACY_CONFIG_FILE);
        fs::write(&config, r#"{"InstallPath":"","MaxDownloads":2}"#).unwrap();
        let settings = dir.path().join("settings.live.json");
        upgrade_from_legacy(&config, dir.path(), &settings, &targets(dir.path()), false, &mut NoHooks).unwrap();
        assert!(fs::read_to_string(&settings).unwrap().contains(r#""MaxDownloads":2"#));
        assert!(!config.exists());
        // `null`: nothing converted, the old file goes all the same.
        fs::write(&config, "null").unwrap();
        fs::remove_file(&settings).unwrap();
        upgrade_from_legacy(&config, dir.path(), &settings, &targets(dir.path()), false, &mut NoHooks).unwrap();
        assert!(!settings.exists() && !config.exists());
        // A damaged file stops the upgrade and stays for the next attempt.
        fs::write(&config, r#"{"MaxDownloads":"x"}"#).unwrap();
        let result = upgrade_from_legacy(&config, dir.path(), &settings, &targets(dir.path()), false, &mut NoHooks);
        assert!(matches!(result, Err(LegacyUpgradeError::InvalidField("MaxDownloads"))));
        assert!(config.exists());
    }

    #[test]
    fn the_settings_are_written_atomically_before_the_old_folders_go() {
        let dir = tempfile::tempdir().unwrap();
        let app_dir = dir.path().join("app");
        let install = app_dir.join("Data");
        write(&install.join("Workshop/440900/1/mod.pak"), "pak");
        let config = app_dir.join(LEGACY_CONFIG_FILE);
        write(&config, r#"{"InstallPath":"%APP_DIRECTORY%/Data","MaxDownloads":3}"#);
        let settings = dir.path().join("config").join("settings.live.json");
        write(&settings, "previous");
        let targets = targets(dir.path());

        // A write that fails (the folder of the settings is a file) leaves the old data and settings file in place.
        let blocked = dir.path().join("blocked");
        write(&blocked, "a file, no folder");
        let result =
            upgrade_from_legacy(&config, &app_dir, &blocked.join("settings.live.json"), &targets, false, &mut NoHooks);
        assert!(matches!(result, Err(LegacyUpgradeError::Io(_))));
        assert!(install.join("Workshop/440900/1/mod.pak").is_file() && config.is_file());

        let mut hooks = Recorder { watch: Some(settings.clone()), ..Default::default() };
        upgrade_from_legacy(&config, &app_dir, &settings, &targets, false, &mut hooks).unwrap();
        assert_eq!(hooks.seen.first(), Some(&true), "the settings are there before the first folder is moved");
        assert!(fs::read_to_string(&settings).unwrap().contains(r#""MaxDownloads":3"#));
        assert_eq!(fs::read_to_string(dir.path().join("config/settings.live.json.bak")).unwrap(), "previous");
        assert!(!dir.path().join("config/settings.live.json.tmp").exists());
        assert!(!install.join("Workshop").exists() && !config.exists());
    }

    #[cfg(unix)]
    #[test]
    fn linked_folders_are_not_entered_and_linked_destinations_refused() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        let outside = dir.path().join("outside");
        write(&outside.join("secret.txt"), "x");
        write(&source.join("real/file.txt"), "file");
        std::os::unix::fs::symlink(&outside, source.join("linked")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), source.join("file-link.txt")).unwrap();
        let destination = dir.path().join("destination");
        let mut values = Vec::new();
        copy_directory(&source, &destination, &mut |v| values.push(v)).unwrap();
        assert_eq!(fs::read_to_string(destination.join("real/file.txt")).unwrap(), "file");
        assert!(!destination.join("linked").exists());
        assert_eq!(fs::read_to_string(destination.join("file-link.txt")).unwrap(), "x", "a linked file is copied");
        assert!(values.windows(2).all(|w| w[0] <= w[1]) && values.last() == Some(&1.0));

        let linked_destination = dir.path().join("linked-destination");
        fs::create_dir_all(&linked_destination).unwrap();
        std::os::unix::fs::symlink(&outside, linked_destination.join("real")).unwrap();
        assert!(copy_directory(&source, &linked_destination, &mut |_| {}).is_err());
    }
}
