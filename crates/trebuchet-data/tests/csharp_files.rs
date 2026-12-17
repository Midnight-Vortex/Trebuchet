//! Files as the C# app 0.9.39 writes them (System.Text.Json, `WriteIndented`, default encoder) are read and written
//! back byte for byte.

use trebuchet_data::json::{NEW_LINE, from_json_str, to_string_indented};
use trebuchet_data::{Config, ServerProfile, SyncProfile, UiConfig};

fn lines(lines: &[&str]) -> String {
    lines.join(NEW_LINE)
}

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned>(text: &str) -> T {
    let value: T = from_json_str(text).unwrap();
    assert_eq!(to_string_indented(&value).unwrap(), text);
    value
}

#[test]
fn settings_file() {
    let text = lines(&[
        "{",
        "  \"AutoUpdateStatus\": 2,",
        "  \"UpdateCheckFrequency\": \"00:10:00\",",
        "  \"UpdateRestartCountdown\": \"00:15:00\",",
        "  \"ClientPath\": \"C:\\\\Program Files (x86)\\\\Steam\\\\steamapps\\\\common\\\\Conan Exiles\",",
        "  \"ManageClient\": true,",
        "  \"MaxDownloads\": 8,",
        "  \"ServerInstanceCount\": 2,",
        "  \"VerifyAll\": false,",
        "  \"SelectedClientModlist\": \"trebuchet://mods/PvP%20Mods\",",
        "  \"SelectedClientProfile\": \"trebuchet://clients/Default\",",
        "  \"SelectedServerModlists\": [",
        "    \"trebuchet://sync/Community\",",
        "    \"trebuchet://mods/PvP%20Mods\"",
        "  ],",
        "  \"SelectedServerProfiles\": [",
        "    \"trebuchet://servers/Exiles%203.0\",",
        "    \"Legacy Name\"",
        "  ],",
        "  \"DataDirectory\": \"\",",
        "  \"ProfileDirectory\": \"D:\\\\Conan\",",
        "  \"ProfileDirectoryCleanup\": \"\",",
        "  \"NotificationServerCrash\": \"Server {serverName} ist abgest\\u00FCrzt\",",
        "  \"NotificationServerOnline\": \"Server {serverName} is now online\",",
        "  \"NotificationServerStop\": \"Server Shutdown: {Reason}\",",
        "  \"NotificationServerManualStop\": \"Manual shutdown requested\",",
        "  \"NotificationServerAutomatedRestart\": \"Automated Restart\",",
        "  \"NotificationServerModUpdate\": \"Mod update detected: {modList}\",",
        "  \"NotificationServerServerUpdate\": \"Game update detected\",",
        "  \"CellId\": 0,",
        "  \"NotificationServerManualRestart\": \"Manual restart requested\",",
        "  \"NotificationExternalIpChanged\": \"The external IP address of {servername} changed from {old_ip} to {ip}\",",
        "  \"NotificationCrashLoop\": \"Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually.\",",
        "  \"NotificationModUpdateDetected\": \"Mod updates found: {modList}. The server restarts to install them.\",",
        "  \"NotificationTimedRestart\": \"{servername} restarts in {minutes} min. Reason: {reason}\",",
        "  \"NotificationTimedStop\": \"{servername} shuts down in {minutes} min. Reason: {reason}\",",
        "  \"NotificationCountdownCancelled\": \"The announced restart or shutdown of {servername} is cancelled.\",",
        "  \"NotificationRestartPostponed\": \"The restart of {servername} is postponed by {minutes} minutes.\",",
        "  \"ScriptBeforeUpdate\": \"\",",
        "  \"ScriptAfterUpdate\": \"\",",
        "  \"InstallPath\": \"\"",
        "}",
    ]);
    let config: Config = round_trip(&text);
    assert_eq!(config.notification_server_crash, "Server {serverName} ist abgestürzt");
    assert_eq!(config.update_check_frequency, trebuchet_data::TimeSpan::from_minutes(10));
    assert_eq!(config.instance_profile(1), "Legacy Name");
}

#[test]
fn server_save_with_sequences() {
    let text = lines(&[
        "{",
        "  \"AdminPassword\": \"\",",
        "  \"CPUThreadAffinity\": 281474976710655,",
        "  \"DisableHighPrecisionMoveTool\": false,",
        "  \"EnableBattleEye\": false,",
        "  \"EnableMultiHome\": false,",
        "  \"EnableRCon\": true,",
        "  \"EnableVAC\": false,",
        "  \"GameClientPort\": 7777,",
        "  \"KillZombies\": false,",
        "  \"Log\": false,",
        "  \"LogFilters\": [",
        "    \"LogOnlineSubsystemFls=Fatal\"",
        "  ],",
        "  \"Map\": \"/Game/Maps/ConanSandbox/ConanSandbox\",",
        "  \"MaximumTickRate\": 30,",
        "  \"MaxPlayers\": 30,",
        "  \"MultiHomeAddress\": \"\",",
        "  \"NoAISpawn\": false,",
        "  \"ProcessPriority\": 0,",
        "  \"RConMaxKarma\": 60,",
        "  \"RConPassword\": \"p\\u0026ss\\u0027word\",",
        "  \"RConPort\": 25575,",
        "  \"RestartWhenDown\": false,",
        "  \"ServerName\": \"\\u003CMVX\\u003E Exiles \\u002B Spa\\u00DF \\uD83D\\uDE00\",",
        "  \"ServerPassword\": \"\",",
        "  \"ServerRegion\": 0,",
        "  \"SourceQueryPort\": 27015,",
        "  \"SudoSuperAdmins\": [],",
        "  \"UseAllCores\": true,",
        "  \"ZombieCheckSeconds\": 300,",
        "  \"AutoRestart\": true,",
        "  \"AutoRestartMinUptime\": \"02:00:00\",",
        "  \"AutoRestartDailyTime\": [",
        "    \"06:00:00\",",
        "    \"18:30:00\"",
        "  ],",
        "  \"AutoRestartMaxPerDay\": 0,",
        "  \"DiscordWebHookNotifications\": \"\",",
        "  \"DiscordBotName\": \"\",",
        "  \"DiscordTimestamp\": false,",
        "  \"NotifyExternalIpChange\": false,",
        "  \"AdditionalArguments\": \"\",",
        "  \"EnableMultiHomeHttp\": true,",
        "  \"EnforceProcessSettings\": false,",
        "  \"RequiresRestartFileCheck\": true,",
        "  \"RConBroadcastMethod\": 0,",
        "  \"UseRestartWarnings\": true,",
        "  \"RestartWarnings\": [",
        "    {",
        "      \"Before\": \"00:05:00\",",
        "      \"Message\": \"The server will restart in 5 minutes... Reason: {reason}\"",
        "    }",
        "  ],",
        "  \"RestartEarlyWhenEmpty\": true,",
        "  \"MessageReady\": \"\",",
        "  \"MessageRestarted\": \"Restarting the server... Reason: {reason}\",",
        "  \"MessageShutdown\": \"\",",
        "  \"BackupOnShutdown\": false,",
        "  \"BackupDirectory\": \"\",",
        "  \"BackupLimitEnabled\": false,",
        "  \"BackupLimitDays\": 7,",
        "  \"ScriptMode\": 0,",
        "  \"ScriptPath\": \"\",",
        "  \"ScriptArguments\": \"\",",
        "  \"VoiceChatMode\": 0,",
        "  \"ThrallMaxRelevantDistance\": 0,",
        "  \"MountModsInPlace\": false,",
        "  \"StoppingSequence\": {",
        "    \"Actions\": [",
        "      {",
        "        \"ActionType\": \"Broadcast\",",
        "        \"Message\": \"Bye \\u0022all\\u0022\\nsee you\",",
        "        \"SendRCon\": true,",
        "        \"SendDiscord\": false,",
        "        \"CancelOnFailure\": false",
        "      },",
        "      {",
        "        \"ActionType\": \"Wait\",",
        "        \"WaitTime\": \"1.00:00:00\",",
        "        \"SkipIfNoPlayers\": true",
        "      },",
        "      {",
        "        \"ActionType\": \"MainAction\"",
        "      },",
        "      {",
        "        \"ActionType\": \"BackupServer\",",
        "        \"CancelOnFailure\": true,",
        "        \"MaxAge\": \"7.00:00:00\"",
        "      },",
        "      {",
        "        \"ActionType\": \"RestRequest\",",
        "        \"CancelOnFailure\": false,",
        "        \"Url\": \"https://example.com/hook?a=1\\u0026b=2\",",
        "        \"HttpMethod\": 1,",
        "        \"Body\": \"{\\u0022server\\u0022:\\u0022{servername}\\u0022}\",",
        "        \"Headers\": \"Content-Type:application/json\",",
        "        \"TimeOut\": \"00:00:10\"",
        "      }",
        "    ]",
        "  },",
        "  \"StartingSequence\": {",
        "    \"Actions\": []",
        "  }",
        "}",
    ]);
    let profile: ServerProfile = round_trip(&text);
    assert_eq!(profile.server_name, "<MVX> Exiles + Spaß 😀");
    assert_eq!(profile.rcon_password, "p&ss'word");
    assert_eq!(profile.stopping_sequence.actions.len(), 5);
    assert_eq!(profile.stopping_sequence.actions[2].discriminator(), "MainAction");
}

#[test]
fn ui_and_sync_files() {
    let ui = lines(&[
        "{",
        "  \"FoldedMenu\": false,",
        "  \"CurrentClientProfile\": \"trebuchet://clients/Default\",",
        "  \"CurrentModlistProfile\": \"\",",
        "  \"CurrentSyncProfile\": \"\",",
        "  \"CurrentServerProfile\": \"trebuchet://servers/Default\",",
        "  \"DisplayProcessPerformance\": true,",
        "  \"DisplayWarningOnKill\": true,",
        "  \"UICulture\": \"de\",",
        "  \"PlateformTheme\": 2,",
        "  \"Experiments\": false,",
        "  \"DebugMode\": false,",
        "  \"AutoRestartAfterCrash\": true,",
        "  \"KeepSystemAwake\": true,",
        "  \"ExampleServerProfileCreated\": true,",
        "  \"ConsoleHistory\": [",
        "    \"broadcast Hallo\"",
        "  ],",
        "  \"ConsoleFilters\": [",
        "    6,",
        "    -2147483642",
        "  ]",
        "}",
    ]);
    let config: UiConfig = round_trip(&ui);
    assert!(config.instance_popup(1));

    let sync = lines(&[
        "{",
        "  \"SyncURL\": \"https://steamcommunity.com/sharedfiles/filedetails/?id=123\",",
        "  \"Modlist\": [",
        "    \"123\"",
        "  ],",
        "  \"ClientConnections\": [",
        "    {",
        "      \"Name\": \"Home\",",
        "      \"IpAddress\": \"1.2.3.4\",",
        "      \"Port\": 7777,",
        "      \"Password\": \"\"",
        "    }",
        "  ]",
        "}",
    ]);
    let profile: SyncProfile = round_trip(&sync);
    assert_eq!(profile.client_connections[0].name, "Home");
}

#[test]
fn backup_zstd_is_written_only_when_on() {
    let mut config = Config::default();
    assert!(!to_string_indented(&config).unwrap().contains("BackupZstd"));
    config.backup_zstd = true;
    let text = to_string_indented(&config).unwrap();
    assert!(text.contains("\"BackupZstd\": true"));
    assert!(from_json_str::<Config>(&text).unwrap().backup_zstd);
}
