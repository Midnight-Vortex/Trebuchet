//! The example server save with every option filled in (port of `Trebuchet/Services/ExampleServerProfile.cs`).
//!
//! It is created once in the UI language ("Example-All-Options" or "Beispiel-Alle-Optionen"), never overwritten and
//! never picked as the default save. An example in any language counts as existing.

use crate::dotnet::TimeSpan;
use crate::files::ProfileStore;
use crate::files::store::ProfileError;
use crate::localized::{UiLanguage, restart_warnings, restarted_message};
use crate::log_filters::ensure_required_server_filters;
use crate::sequence::{BroadcastAction, DiscordWebhookAction, MainAction, Sequence, SequenceAction, WaitOnlineAction};
use crate::server_profile::{RestartWarning, ServerProfile};
use crate::texts;
use std::fs;
use trebuchet_core::constants::EXAMPLE_SERVER_PROFILE_NAMES;

/// Not a valid webhook (it fails the webhook pattern): Trebuchet skips it until the user enters a real URL
/// (`ExampleServerProfile.DiscordWebHookPlaceholder`).
pub const DISCORD_WEB_HOOK_PLACEHOLDER: &str = "https://discord.com/api/webhooks/YOUR_WEBHOOK_ID/YOUR_WEBHOOK_TOKEN";

/// The batch file of the example (`\r\n` line ends): runs after every shutdown, after the backup.
pub const EXAMPLE_SCRIPT: &str = "@echo off\r\n\
rem Example script: runs after every shutdown, after the backup (script mode).\r\n\
rem Arguments from the profile: %1 = server name, %2 = instance\r\n\
echo %date% %time% Server \"%~1\" (instance %2) stopped, backup done >> \"%~dp0script-log.txt\"\r\n\
exit /b 0\r\n";

/// The example save as `ExampleServerProfile.CreateIfMissing` fills it in, for a save named `name` whose script is at
/// `script_path`.
pub fn example_profile(language: UiLanguage, name: &str, script_path: &str) -> ServerProfile {
    let mut log_filters = ServerProfile::log_filters_default();
    ensure_required_server_filters(&mut log_filters);
    let mut warnings = vec![RestartWarning::new(TimeSpan::from_minutes(15), texts::EXAMPLE_WARNING15.get(language))];
    warnings.extend(restart_warnings(language));
    ServerProfile {
        server_name: texts::EXAMPLE_SERVER_NAME.get(language).into(),
        server_password: texts::EXAMPLE_SERVER_PASSWORD.get(language).into(),
        admin_password: texts::EXAMPLE_ADMIN_PASSWORD.get(language).into(),
        max_players: 40,
        sudo_super_admins: vec!["76561190000000000".into()],
        enable_rcon: true,
        rcon_port: 25575,
        rcon_password: texts::EXAMPLE_RCON_PASSWORD.get(language).into(),
        rcon_broadcast_method: 0,
        enable_multi_home: false,
        multi_home_address: "192.168.1.10".into(),
        enable_multi_home_http: true,
        kill_zombies: true,
        zombie_check_seconds: 300,
        restart_when_down: true,
        use_all_cores: true,
        process_priority: 1,
        enforce_process_settings: true,
        additional_arguments: "-nosound".into(),
        voice_chat_mode: ServerProfile::VOICE_CHAT_DISABLED,
        log_filters,
        auto_restart: true,
        auto_restart_min_uptime: TimeSpan::from_hours(2),
        auto_restart_daily_time: vec![TimeSpan::from_hours(6), TimeSpan::from_hours(18)],
        auto_restart_max_per_day: 2,
        requires_restart_file_check: true,
        use_restart_warnings: true,
        restart_warnings: warnings,
        restart_early_when_empty: true,
        message_ready: texts::EXAMPLE_MESSAGE_READY.get(language).into(),
        message_restarted: restarted_message(language).into(),
        message_shutdown: texts::EXAMPLE_MESSAGE_SHUTDOWN.get(language).into(),
        backup_on_shutdown: true,
        backup_directory: format!(r"%USERPROFILE%\Documents\Conan-Backups\{name}"),
        backup_limit_enabled: true,
        backup_limit_days: 14,
        script_mode: ServerProfile::SCRIPT_MODE_SHUTDOWN_AFTER_BACKUP,
        script_path: script_path.into(),
        script_arguments: "\"{servername}\" {instance}".into(),
        discord_web_hook_notifications: DISCORD_WEB_HOOK_PLACEHOLDER.into(),
        discord_bot_name: "{servername}".into(),
        discord_timestamp: true,
        notify_external_ip_change: true,
        // A custom stopping sequence would replace the restart warnings, so only the starting sequence is used.
        stopping_sequence: Sequence::default(),
        starting_sequence: Sequence {
            actions: vec![
                SequenceAction::MainAction(MainAction {}),
                SequenceAction::WaitOnline(WaitOnlineAction {
                    time_out: TimeSpan::from_minutes(10),
                    ..Default::default()
                }),
                SequenceAction::Broadcast(BroadcastAction {
                    message: texts::EXAMPLE_MESSAGE_ONLINE.get(language).into(),
                    send_rcon: true,
                    send_discord: false,
                    ..Default::default()
                }),
                SequenceAction::DiscordWebhook(DiscordWebhookAction {
                    message: replace_line_endings(texts::EXAMPLE_DISCORD_MESSAGE.get(language), "\n"),
                    discord_web_hook: DISCORD_WEB_HOOK_PLACEHOLDER.into(),
                    ..Default::default()
                }),
            ],
        },
        ..ServerProfile::default()
    }
}

/// `string.ReplaceLineEndings(newLine)` for `\r\n`, `\r` and `\n`.
fn replace_line_endings(text: &str, new_line: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', new_line)
}

/// Port of `ExampleServerProfile.CreateIfMissing`: when no example save exists (in any language), creates the save
/// named after `language` with its script (`example-after-backup.bat`), every option and its readme (`\r\n` line
/// ends). Returns the name of the new save, or `None` when an example exists.
pub fn create_example_if_missing(
    servers: &ProfileStore<ServerProfile>,
    language: UiLanguage,
) -> Result<Option<String>, ProfileError> {
    if EXAMPLE_SERVER_PROFILE_NAMES.iter().any(|name| servers.base_folder().join(name).is_dir()) {
        return Ok(None);
    }
    let name = texts::EXAMPLE_PROFILE_NAME.get(language);
    servers.create(name)?;
    let folder = servers.directory(name);
    let script = folder.join(texts::EXAMPLE_SCRIPT_FILE_NAME.get(language));
    fs::write(&script, EXAMPLE_SCRIPT).map_err(|source| ProfileError::Io { path: script.clone(), source })?;

    let profile = example_profile(language, name, &script.to_string_lossy());
    servers.save(name, &profile)?;

    let readme = folder.join(texts::EXAMPLE_README_FILE_NAME.get(language));
    fs::write(&readme, replace_line_endings(texts::EXAMPLE_README.get(language), "\r\n"))
        .map_err(|source| ProfileError::Io { path: readme.clone(), source })?;
    Ok(Some(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn created_once_never_default() {
        // ModListDisplayChecks: "Example server save: created once in the UI language, never overwritten, never
        // picked as default save".
        let dir = tempfile::tempdir().unwrap();
        let servers = ProfileStore::<ServerProfile>::new(dir.path());
        let created = create_example_if_missing(&servers, UiLanguage::German).unwrap();
        assert_eq!(created.as_deref(), Some("Beispiel-Alle-Optionen"));
        let example = servers.load("Beispiel-Alle-Optionen").unwrap();
        let actions = &example.starting_sequence.actions;
        assert_eq!(actions.len(), 4);
        assert!(matches!(&actions[2], SequenceAction::Broadcast(b) if b.send_rcon && !b.send_discord));
        assert!(matches!(&actions[3], SequenceAction::DiscordWebhook(h) if h.message.contains("\nSpieler: {players}")));
        assert_eq!(example.restart_warnings.len(), 4);
        assert_eq!(example.restart_warnings[0].before, TimeSpan::from_minutes(15));
        assert!(example.enable_rcon);
        assert!(example.log_filters.iter().any(|f| f == "LogOnlineSubsystemFls=Fatal"));
        assert!(std::path::Path::new(&example.script_path).is_file());
        assert!(dir.path().join("Beispiel-Alle-Optionen").join("LIESMICH.txt").is_file());
        let readme = fs::read_to_string(dir.path().join("Beispiel-Alle-Optionen").join("LIESMICH.txt")).unwrap();
        assert!(readme.contains("\r\n") && !readme.replace("\r\n", "").contains('\n'));
        let webhook = Regex::new(r"https://(?:\w+\.)?discord(?:app)?\.com/api/webhooks/([0-9]+)/([\w-]+)").unwrap();
        assert!(
            !example.discord_web_hooks().iter().any(|hook| webhook.is_match(hook)),
            "the placeholder is never called"
        );

        assert_eq!(create_example_if_missing(&servers, UiLanguage::German).unwrap(), None, "never overwritten");
        assert_eq!(create_example_if_missing(&servers, UiLanguage::English).unwrap(), None, "another language counts");
        assert_eq!(servers.default_name().unwrap(), "Default", "never the default save");
        for language in UiLanguage::ALL {
            assert!(EXAMPLE_SERVER_PROFILE_NAMES.contains(&texts::EXAMPLE_PROFILE_NAME.get(language)));
        }
    }

    #[test]
    fn english_example() {
        let profile = example_profile(UiLanguage::English, "Example-All-Options", "script.bat");
        assert_eq!(profile.server_name, "Example server (all options)");
        assert_eq!(profile.backup_directory, r"%USERPROFILE%\Documents\Conan-Backups\Example-All-Options");
        assert_eq!(profile.restart_warnings[1].message, ServerProfile::RESTART_WARNING_MESSAGES_DEFAULT[0]);
        assert_eq!(profile.auto_restart_daily_time, [TimeSpan::from_hours(6), TimeSpan::from_hours(18)]);
        assert_eq!(profile.voice_chat_mode, 1);
        assert_eq!(profile.script_mode, 3);
    }
}
