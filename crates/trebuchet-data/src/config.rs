//! Settings of one edition, `settings.<live|enhanced|enhanced.ptc>.json` (port of `TrebuchetLib/Config.cs`).

use crate::dotnet::TimeSpan;
use crate::json::{null_as_default, null_items_as_default};
use serde::{Deserialize, Serialize};

/// Values of [`Config::auto_update_status`] (port of the C# class `AutoUpdateStatus`).
pub mod auto_update_status {
    /// Never check for updates.
    pub const NEVER: i32 = 0;
    /// Check once when Trebuchet starts.
    pub const ONLY_ON_START: i32 = 1;
    /// Check every [`super::Config::update_check_frequency`].
    pub const CHECK_FOR_UPDATES: i32 = 2;
}

/// Port of `Config`: the settings of one edition. Field order is the property order of the C# class, so the file is
/// written the same way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// `AutoUpdateStatus` (see [`auto_update_status`]), default 1.
    #[serde(rename = "AutoUpdateStatus")]
    pub auto_update_status: i32,
    /// `UpdateCheckFrequency`, default 5 minutes.
    #[serde(rename = "UpdateCheckFrequency")]
    pub update_check_frequency: TimeSpan,
    /// `UpdateRestartCountdown`: how long the players are warned before a restart for an update (zero: only the
    /// warnings of the save), default 15 minutes, at most [`Config::UPDATE_RESTART_COUNTDOWN_MAXIMUM`].
    #[serde(rename = "UpdateRestartCountdown")]
    pub update_restart_countdown: TimeSpan,
    /// `ClientPath`: folder of the game client.
    #[serde(rename = "ClientPath", deserialize_with = "null_as_default")]
    pub client_path: String,
    /// `ManageClient`: Trebuchet manages the `Saved` folder of the client.
    #[serde(rename = "ManageClient")]
    pub manage_client: bool,
    /// `MaxDownloads`, default 8.
    #[serde(rename = "MaxDownloads")]
    pub max_downloads: i32,
    /// `ServerInstanceCount`, default 0.
    #[serde(rename = "ServerInstanceCount")]
    pub server_instance_count: i32,
    /// `VerifyAll`.
    #[serde(rename = "VerifyAll")]
    pub verify_all: bool,
    /// `BackupZstd` (only in the Rust version): backups are packed with Zstandard instead of Deflate, about twice as
    /// fast and a quarter smaller. The Windows Explorer cannot open such zips; 7-Zip with Zstandard support can.
    /// Written only when on, so the file stays as the C# app writes it.
    #[serde(rename = "BackupZstd", skip_serializing_if = "std::ops::Not::not")]
    pub backup_zstd: bool,
    /// `SelectedClientModlist`: reference (URI or legacy plain name) of the mod list of the client.
    #[serde(rename = "SelectedClientModlist", deserialize_with = "null_as_default")]
    pub selected_client_modlist: String,
    /// `SelectedClientProfile`: reference of the client save.
    #[serde(rename = "SelectedClientProfile", deserialize_with = "null_as_default")]
    pub selected_client_profile: String,
    /// `SelectedServerModlists`: mod list reference per server instance.
    #[serde(rename = "SelectedServerModlists", deserialize_with = "null_items_as_default")]
    pub selected_server_modlists: Vec<String>,
    /// `SelectedServerProfiles`: server save reference per server instance.
    #[serde(rename = "SelectedServerProfiles", deserialize_with = "null_items_as_default")]
    pub selected_server_profiles: Vec<String>,
    /// `DataDirectory`: server instances and the workshop. Empty: `%ProgramData%\totchinuko\trebuchet`.
    #[serde(rename = "DataDirectory", deserialize_with = "null_as_default")]
    pub data_directory: String,
    /// `ProfileDirectory`: root of saves, mod lists, sync lists and backups. Empty: the Documents folder.
    #[serde(rename = "ProfileDirectory", deserialize_with = "null_as_default")]
    pub profile_directory: String,
    /// `ProfileDirectoryCleanup`: the root the data was moved away from, removed at the next start.
    #[serde(rename = "ProfileDirectoryCleanup", deserialize_with = "null_as_default")]
    pub profile_directory_cleanup: String,
    /// `NotificationServerCrash`.
    #[serde(rename = "NotificationServerCrash", deserialize_with = "null_as_default")]
    pub notification_server_crash: String,
    /// `NotificationServerOnline`.
    #[serde(rename = "NotificationServerOnline", deserialize_with = "null_as_default")]
    pub notification_server_online: String,
    /// `NotificationServerStop`.
    #[serde(rename = "NotificationServerStop", deserialize_with = "null_as_default")]
    pub notification_server_stop: String,
    /// `NotificationServerManualStop`.
    #[serde(rename = "NotificationServerManualStop", deserialize_with = "null_as_default")]
    pub notification_server_manual_stop: String,
    /// `NotificationServerAutomatedRestart`.
    #[serde(rename = "NotificationServerAutomatedRestart", deserialize_with = "null_as_default")]
    pub notification_server_automated_restart: String,
    /// `NotificationServerModUpdate`.
    #[serde(rename = "NotificationServerModUpdate", deserialize_with = "null_as_default")]
    pub notification_server_mod_update: String,
    /// `NotificationServerServerUpdate`.
    #[serde(rename = "NotificationServerServerUpdate", deserialize_with = "null_as_default")]
    pub notification_server_server_update: String,
    /// `CellId` (Steam CDN cell), default 0.
    #[serde(rename = "CellId")]
    pub cell_id: u32,
    /// `NotificationServerManualRestart`.
    #[serde(rename = "NotificationServerManualRestart", deserialize_with = "null_as_default")]
    pub notification_server_manual_restart: String,
    /// `NotificationExternalIpChanged`.
    #[serde(rename = "NotificationExternalIpChanged", deserialize_with = "null_as_default")]
    pub notification_external_ip_changed: String,
    /// `NotificationCrashLoop`.
    #[serde(rename = "NotificationCrashLoop", deserialize_with = "null_as_default")]
    pub notification_crash_loop: String,
    /// `NotificationModUpdateDetected`.
    #[serde(rename = "NotificationModUpdateDetected", deserialize_with = "null_as_default")]
    pub notification_mod_update_detected: String,
    /// `NotificationTimedRestart`.
    #[serde(rename = "NotificationTimedRestart", deserialize_with = "null_as_default")]
    pub notification_timed_restart: String,
    /// `NotificationTimedStop`.
    #[serde(rename = "NotificationTimedStop", deserialize_with = "null_as_default")]
    pub notification_timed_stop: String,
    /// `NotificationCountdownCancelled`.
    #[serde(rename = "NotificationCountdownCancelled", deserialize_with = "null_as_default")]
    pub notification_countdown_cancelled: String,
    /// `NotificationRestartPostponed`.
    #[serde(rename = "NotificationRestartPostponed", deserialize_with = "null_as_default")]
    pub notification_restart_postponed: String,
    /// `ScriptBeforeUpdate`.
    #[serde(rename = "ScriptBeforeUpdate", deserialize_with = "null_as_default")]
    pub script_before_update: String,
    /// `ScriptAfterUpdate`.
    #[serde(rename = "ScriptAfterUpdate", deserialize_with = "null_as_default")]
    pub script_after_update: String,
    /// Obsolete `InstallPath` of the old install folder (legacy upgrade). The C# attribute
    /// `JsonIgnore(WhenWritingDefault)` only skips `null`, so the empty default is written too.
    #[serde(rename = "InstallPath", deserialize_with = "null_as_default")]
    pub install_path: String,
}

impl Config {
    /// `AutoUpdateStatusDefault`.
    pub const AUTO_UPDATE_STATUS_DEFAULT: i32 = 1;
    /// `MaxDownloadsDefault`.
    pub const MAX_DOWNLOADS_DEFAULT: i32 = 8;
    /// `ServerInstanceCountDefault`.
    pub const SERVER_INSTANCE_COUNT_DEFAULT: i32 = 0;
    /// `CellIdDefault`.
    pub const CELL_ID_DEFAULT: u32 = 0;
    /// `UpdateCheckFrequencyDefault`: 5 minutes.
    pub const UPDATE_CHECK_FREQUENCY_DEFAULT: TimeSpan = TimeSpan::from_minutes(5);
    /// `UpdateRestartCountdownDefault`: 15 minutes.
    pub const UPDATE_RESTART_COUNTDOWN_DEFAULT: TimeSpan = TimeSpan::from_minutes(15);
    /// `UpdateRestartCountdownMaximum`: 6 hours.
    pub const UPDATE_RESTART_COUNTDOWN_MAXIMUM: TimeSpan = TimeSpan::from_hours(6);

    /// `NotificationServerCrashDefault`.
    pub const NOTIFICATION_SERVER_CRASH_DEFAULT: &'static str = "Server {serverName} has crashed";
    /// `NotificationServerOnlineDefault`.
    pub const NOTIFICATION_SERVER_ONLINE_DEFAULT: &'static str = "Server {serverName} is now online";
    /// `NotificationServerStopDefault`.
    pub const NOTIFICATION_SERVER_STOP_DEFAULT: &'static str = "Server Shutdown: {Reason}";
    /// `NotificationServerManualStopDefault`.
    pub const NOTIFICATION_SERVER_MANUAL_STOP_DEFAULT: &'static str = "Manual shutdown requested";
    /// `NotificationServerAutomatedRestartDefault`.
    pub const NOTIFICATION_SERVER_AUTOMATED_RESTART_DEFAULT: &'static str = "Automated Restart";
    /// `NotificationServerModUpdateDefault`.
    pub const NOTIFICATION_SERVER_MOD_UPDATE_DEFAULT: &'static str = "Mod update detected: {modList}";
    /// `NotificationServerServerUpdateDefault`.
    pub const NOTIFICATION_SERVER_SERVER_UPDATE_DEFAULT: &'static str = "Game update detected";
    /// `NotificationServerManualRestartDefault`.
    pub const NOTIFICATION_SERVER_MANUAL_RESTART_DEFAULT: &'static str = "Manual restart requested";
    /// `NotificationTimedRestartDefault`.
    pub const NOTIFICATION_TIMED_RESTART_DEFAULT: &'static str =
        "{servername} restarts in {minutes} min. Reason: {reason}";
    /// `NotificationTimedStopDefault`.
    pub const NOTIFICATION_TIMED_STOP_DEFAULT: &'static str =
        "{servername} shuts down in {minutes} min. Reason: {reason}";
    /// `NotificationCountdownCancelledDefault`.
    pub const NOTIFICATION_COUNTDOWN_CANCELLED_DEFAULT: &'static str =
        "The announced restart or shutdown of {servername} is cancelled.";
    /// `NotificationRestartPostponedDefault`.
    pub const NOTIFICATION_RESTART_POSTPONED_DEFAULT: &'static str =
        "The restart of {servername} is postponed by {minutes} minutes.";
    /// `NotificationModUpdateDetectedDefault`.
    pub const NOTIFICATION_MOD_UPDATE_DETECTED_DEFAULT: &'static str =
        "Mod updates found: {modList}. The server restarts to install them.";
    /// `NotificationCrashLoopDefault`.
    pub const NOTIFICATION_CRASH_LOOP_DEFAULT: &'static str = "Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually.";
    /// `NotificationExternalIpChangedDefault`.
    pub const NOTIFICATION_EXTERNAL_IP_CHANGED_DEFAULT: &'static str =
        "The external IP address of {servername} changed from {old_ip} to {ip}";

    /// Port of `SetInstanceParameters`.
    pub fn set_instance_parameters(&mut self, instance: usize, modlist: &str, profile: &str) {
        self.set_instance_modlist(instance, modlist);
        self.set_instance_profile(instance, profile);
    }

    /// Port of `SetInstanceModlist`: grows the list as needed (new entries are empty; C# fills them with null, which
    /// it writes as `null` and reads back as empty).
    pub fn set_instance_modlist(&mut self, instance: usize, modlist: &str) {
        if self.selected_server_modlists.len() <= instance {
            self.selected_server_modlists.resize(instance + 1, String::new());
        }
        self.selected_server_modlists[instance] = modlist.to_string();
    }

    /// Port of `SetInstanceProfile`.
    pub fn set_instance_profile(&mut self, instance: usize, profile: &str) {
        if self.selected_server_profiles.len() <= instance {
            self.selected_server_profiles.resize(instance + 1, String::new());
        }
        self.selected_server_profiles[instance] = profile.to_string();
    }

    /// Port of `GetInstanceModlist`: empty when the instance has none.
    pub fn instance_modlist(&self, instance: usize) -> &str {
        self.selected_server_modlists.get(instance).map_or("", String::as_str)
    }

    /// Port of `GetInstanceProfile`: empty when the instance has none.
    pub fn instance_profile(&self, instance: usize) -> &str {
        self.selected_server_profiles.get(instance).map_or("", String::as_str)
    }

    /// Port of `GetInstancesUsing`: the server instances (below `ServerInstanceCount`) whose save or mod list is the
    /// profile with this URI. A profile in this list must not be deleted ("profile in use by instances").
    pub fn instances_using(&self, uri: &str) -> Vec<usize> {
        (0..usize::try_from(self.server_instance_count).unwrap_or(0))
            .filter(|&i| {
                is_same_reference(self.instance_profile(i), uri) || is_same_reference(self.instance_modlist(i), uri)
            })
            .collect()
    }

    /// Port of `ReplaceReference`: points every selection of a renamed save or mod list to its new URI (compared
    /// without case, profile names are Windows file names). Returns true when a selection changed.
    pub fn replace_reference(&mut self, old_uri: &str, new_uri: &str) -> bool {
        let mut changed = false;
        let lists = [&mut self.selected_server_profiles, &mut self.selected_server_modlists];
        for list in lists {
            for entry in list.iter_mut() {
                if is_same_reference(entry, old_uri) {
                    *entry = new_uri.to_string();
                    changed = true;
                }
            }
        }
        for entry in [&mut self.selected_client_profile, &mut self.selected_client_modlist] {
            if is_same_reference(entry, old_uri) {
                *entry = new_uri.to_string();
                changed = true;
            }
        }
        changed
    }

    /// The value of every notification template with its C# property name, in the order of the class.
    pub fn notification_templates(&self) -> [(&'static str, &str); 15] {
        [
            ("NotificationServerCrash", &self.notification_server_crash),
            ("NotificationServerOnline", &self.notification_server_online),
            ("NotificationServerStop", &self.notification_server_stop),
            ("NotificationServerManualStop", &self.notification_server_manual_stop),
            ("NotificationServerAutomatedRestart", &self.notification_server_automated_restart),
            ("NotificationServerModUpdate", &self.notification_server_mod_update),
            ("NotificationServerServerUpdate", &self.notification_server_server_update),
            ("NotificationServerManualRestart", &self.notification_server_manual_restart),
            ("NotificationExternalIpChanged", &self.notification_external_ip_changed),
            ("NotificationCrashLoop", &self.notification_crash_loop),
            ("NotificationModUpdateDetected", &self.notification_mod_update_detected),
            ("NotificationTimedRestart", &self.notification_timed_restart),
            ("NotificationTimedStop", &self.notification_timed_stop),
            ("NotificationCountdownCancelled", &self.notification_countdown_cancelled),
            ("NotificationRestartPostponed", &self.notification_restart_postponed),
        ]
    }
}

/// `Config.IsSameReference`: a non-empty reference equal to `b` without regard to case (`OrdinalIgnoreCase`).
pub fn is_same_reference(a: &str, b: &str) -> bool {
    !a.is_empty() && crate::text::eq_ignore_case(a, b)
}

impl Default for Config {
    fn default() -> Self {
        Config {
            auto_update_status: Self::AUTO_UPDATE_STATUS_DEFAULT,
            update_check_frequency: Self::UPDATE_CHECK_FREQUENCY_DEFAULT,
            update_restart_countdown: Self::UPDATE_RESTART_COUNTDOWN_DEFAULT,
            client_path: String::new(),
            manage_client: false,
            max_downloads: Self::MAX_DOWNLOADS_DEFAULT,
            server_instance_count: Self::SERVER_INSTANCE_COUNT_DEFAULT,
            verify_all: false,
            backup_zstd: false,
            selected_client_modlist: String::new(),
            selected_client_profile: String::new(),
            selected_server_modlists: Vec::new(),
            selected_server_profiles: Vec::new(),
            data_directory: String::new(),
            profile_directory: String::new(),
            profile_directory_cleanup: String::new(),
            notification_server_crash: Self::NOTIFICATION_SERVER_CRASH_DEFAULT.into(),
            notification_server_online: Self::NOTIFICATION_SERVER_ONLINE_DEFAULT.into(),
            notification_server_stop: Self::NOTIFICATION_SERVER_STOP_DEFAULT.into(),
            notification_server_manual_stop: Self::NOTIFICATION_SERVER_MANUAL_STOP_DEFAULT.into(),
            notification_server_automated_restart: Self::NOTIFICATION_SERVER_AUTOMATED_RESTART_DEFAULT.into(),
            notification_server_mod_update: Self::NOTIFICATION_SERVER_MOD_UPDATE_DEFAULT.into(),
            notification_server_server_update: Self::NOTIFICATION_SERVER_SERVER_UPDATE_DEFAULT.into(),
            cell_id: Self::CELL_ID_DEFAULT,
            notification_server_manual_restart: Self::NOTIFICATION_SERVER_MANUAL_RESTART_DEFAULT.into(),
            notification_external_ip_changed: Self::NOTIFICATION_EXTERNAL_IP_CHANGED_DEFAULT.into(),
            notification_crash_loop: Self::NOTIFICATION_CRASH_LOOP_DEFAULT.into(),
            notification_mod_update_detected: Self::NOTIFICATION_MOD_UPDATE_DETECTED_DEFAULT.into(),
            notification_timed_restart: Self::NOTIFICATION_TIMED_RESTART_DEFAULT.into(),
            notification_timed_stop: Self::NOTIFICATION_TIMED_STOP_DEFAULT.into(),
            notification_countdown_cancelled: Self::NOTIFICATION_COUNTDOWN_CANCELLED_DEFAULT.into(),
            notification_restart_postponed: Self::NOTIFICATION_RESTART_POSTPONED_DEFAULT.into(),
            script_before_update: String::new(),
            script_after_update: String::new(),
            install_path: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{from_json_str, to_string_indented};

    #[test]
    fn defaults_and_round_trip() {
        let config = Config::default();
        let json = to_string_indented(&config).unwrap();
        assert!(json.starts_with("{"));
        assert!(json.contains("\"UpdateCheckFrequency\": \"00:05:00\""));
        assert!(json.contains("\"UpdateRestartCountdown\": \"00:15:00\""));
        assert!(json.contains("\"InstallPath\": \"\""));
        assert!(json.contains("\"CellId\": 0"));
        let back: Config = from_json_str(&json).unwrap();
        assert_eq!(back, config);
        let empty: Config = from_json_str("{}").unwrap();
        assert_eq!(empty, config);
    }

    #[test]
    fn reads_csharp_file_with_nulls_and_unknown_properties() {
        let json = r#"{"AutoUpdateStatus":2,"SelectedServerModlists":["trebuchet://mods/A",null],"ClientPath":null,
            "Unknown":{"x":1},"InstallPath":"C:\\Old","ServerInstanceCount":2}"#;
        let config: Config = from_json_str(json).unwrap();
        assert_eq!(config.auto_update_status, 2);
        assert_eq!(config.selected_server_modlists, ["trebuchet://mods/A", ""]);
        assert_eq!(config.client_path, "");
        assert_eq!(config.install_path, r"C:\Old");
        assert!(from_json_str::<Config>(r#"{"ServerInstanceCount":"three"}"#).is_err());
    }

    #[test]
    fn references() {
        let mut config = Config { server_instance_count: 3, ..Config::default() };
        config.set_instance_parameters(1, "trebuchet://mods/List", "trebuchet://servers/Save");
        config.set_instance_modlist(4, "trebuchet://mods/list");
        assert_eq!(config.selected_server_modlists.len(), 5);
        assert_eq!(config.instance_profile(0), "");
        assert_eq!(config.instance_profile(9), "");
        assert_eq!(config.instances_using("trebuchet://mods/LIST"), [1]);
        assert_eq!(config.instances_using("trebuchet://servers/Save"), [1]);
        assert!(config.instances_using("").is_empty());

        config.selected_client_modlist = "TREBUCHET://MODS/LIST".into();
        assert!(config.replace_reference("trebuchet://mods/List", "trebuchet://mods/Renamed"));
        assert_eq!(config.instance_modlist(1), "trebuchet://mods/Renamed");
        assert_eq!(config.instance_modlist(4), "trebuchet://mods/Renamed");
        assert_eq!(config.selected_client_modlist, "trebuchet://mods/Renamed");
        assert_eq!(config.instance_profile(1), "trebuchet://servers/Save");
        assert!(!config.replace_reference("trebuchet://mods/List", "x"));
        assert!(!config.replace_reference("", "x"));
    }
}
