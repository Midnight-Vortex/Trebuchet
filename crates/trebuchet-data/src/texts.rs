//! Texts of `Trebuchet/Assets/Resources*.resx` the data model needs (generated from the resx files; French has
//! none of these keys and falls back to English like the .NET resource lookup).

/// A resource key with its English and German text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Text {
    /// The resource key.
    pub key: &'static str,
    /// The neutral (English) text.
    pub en: &'static str,
    /// The German text.
    pub de: &'static str,
    /// The French text, `None` when the French resources do not have the key.
    pub fr: Option<&'static str>,
}

/// `DefaultNotificationServerCrash`.
pub const DEFAULT_NOTIFICATION_SERVER_CRASH: Text = Text {
    key: "DefaultNotificationServerCrash",
    en: "Server {serverName} has crashed",
    de: "Server {serverName} ist abgestürzt",
    fr: None,
};
/// `DefaultNotificationServerOnline`.
pub const DEFAULT_NOTIFICATION_SERVER_ONLINE: Text = Text {
    key: "DefaultNotificationServerOnline",
    en: "Server {serverName} is now online",
    de: "Server {serverName} ist jetzt online",
    fr: None,
};
/// `DefaultNotificationServerStop`.
pub const DEFAULT_NOTIFICATION_SERVER_STOP: Text = Text {
    key: "DefaultNotificationServerStop",
    en: "Server Shutdown: {Reason}",
    de: "Server wird heruntergefahren: {Reason}",
    fr: None,
};
/// `DefaultNotificationServerManualStop`.
pub const DEFAULT_NOTIFICATION_SERVER_MANUAL_STOP: Text = Text {
    key: "DefaultNotificationServerManualStop",
    en: "Manual shutdown requested",
    de: "Manuelles Herunterfahren angefordert",
    fr: None,
};
/// `DefaultNotificationServerManualRestart`.
pub const DEFAULT_NOTIFICATION_SERVER_MANUAL_RESTART: Text = Text {
    key: "DefaultNotificationServerManualRestart",
    en: "Manual restart requested",
    de: "Manueller Neustart angefordert",
    fr: None,
};
/// `DefaultNotificationServerAutomatedRestart`.
pub const DEFAULT_NOTIFICATION_SERVER_AUTOMATED_RESTART: Text = Text {
    key: "DefaultNotificationServerAutomatedRestart",
    en: "Automated Restart",
    de: "Automatischer Neustart",
    fr: None,
};
/// `DefaultNotificationServerModUpdate`.
pub const DEFAULT_NOTIFICATION_SERVER_MOD_UPDATE: Text = Text {
    key: "DefaultNotificationServerModUpdate",
    en: "Mod update detected: {modList}",
    de: "Mod-Update erkannt: {modList}",
    fr: None,
};
/// `DefaultNotificationServerServerUpdate`.
pub const DEFAULT_NOTIFICATION_SERVER_SERVER_UPDATE: Text = Text {
    key: "DefaultNotificationServerServerUpdate",
    en: "Game update detected",
    de: "Spiel-Update erkannt",
    fr: None,
};
/// `DefaultNotificationExternalIpChanged`.
pub const DEFAULT_NOTIFICATION_EXTERNAL_IP_CHANGED: Text = Text {
    key: "DefaultNotificationExternalIpChanged",
    en: "The external IP address of {servername} changed from {old_ip} to {ip}",
    de: "Die externe IP-Adresse von {servername} hat sich von {old_ip} auf {ip} geändert",
    fr: None,
};
/// `DefaultNotificationCrashLoop`.
pub const DEFAULT_NOTIFICATION_CRASH_LOOP: Text = Text {
    key: "DefaultNotificationCrashLoop",
    en: "Server {servername} crashed {count} times within {minutes} minutes, automatic restart is paused. Check the logs and start it manually.",
    de: "Server {servername} ist innerhalb von {minutes} Minuten {count}-mal abgestürzt, der automatische Neustart ist pausiert. Bitte die Logs prüfen und den Server manuell starten.",
    fr: None,
};
/// `DefaultNotificationModUpdateDetected`.
pub const DEFAULT_NOTIFICATION_MOD_UPDATE_DETECTED: Text = Text {
    key: "DefaultNotificationModUpdateDetected",
    en: "Mod updates found: {modList}. The server restarts to install them.",
    de: "Mod-Updates gefunden: {modList}. Der Server startet zum Installieren neu.",
    fr: None,
};
/// `DefaultNotificationTimedRestart`.
pub const DEFAULT_NOTIFICATION_TIMED_RESTART: Text = Text {
    key: "DefaultNotificationTimedRestart",
    en: "{servername} restarts in {minutes} min. Reason: {reason}",
    de: "{servername} startet in {minutes} Min. neu. Grund: {reason}",
    fr: None,
};
/// `DefaultNotificationTimedStop`.
pub const DEFAULT_NOTIFICATION_TIMED_STOP: Text = Text {
    key: "DefaultNotificationTimedStop",
    en: "{servername} shuts down in {minutes} min. Reason: {reason}",
    de: "{servername} wird in {minutes} Min. heruntergefahren. Grund: {reason}",
    fr: None,
};
/// `DefaultNotificationCountdownCancelled`.
pub const DEFAULT_NOTIFICATION_COUNTDOWN_CANCELLED: Text = Text {
    key: "DefaultNotificationCountdownCancelled",
    en: "The announced restart or shutdown of {servername} is cancelled.",
    de: "Der angekündigte Neustart bzw. Stopp von {servername} fällt aus.",
    fr: None,
};
/// `DefaultNotificationRestartPostponed`.
pub const DEFAULT_NOTIFICATION_RESTART_POSTPONED: Text = Text {
    key: "DefaultNotificationRestartPostponed",
    en: "The restart of {servername} is postponed by {minutes} minutes.",
    de: "Der Neustart von {servername} wurde um {minutes} Minuten verschoben.",
    fr: None,
};
/// `DefaultMessageRestarted`.
pub const DEFAULT_MESSAGE_RESTARTED: Text = Text {
    key: "DefaultMessageRestarted",
    en: "Restarting the server... Reason: {reason}",
    de: "Der Server wird neu gestartet... Grund: {reason}",
    fr: None,
};
/// `DefaultRestartWarning1`.
pub const DEFAULT_RESTART_WARNING1: Text = Text {
    key: "DefaultRestartWarning1",
    en: "The server will restart in 5 minutes... Reason: {reason}",
    de: "Der Server startet in 5 Minuten neu... Grund: {reason}",
    fr: None,
};
/// `DefaultRestartWarning2`.
pub const DEFAULT_RESTART_WARNING2: Text = Text {
    key: "DefaultRestartWarning2",
    en: "3 minutes before server restart! Reason: {reason}",
    de: "Noch 3 Minuten bis zum Server-Neustart! Grund: {reason}",
    fr: None,
};
/// `DefaultRestartWarning3`.
pub const DEFAULT_RESTART_WARNING3: Text = Text {
    key: "DefaultRestartWarning3",
    en: "ONE MINUTE BEFORE RESTART, GET SAFE! Reason: {reason}",
    de: "NOCH EINE MINUTE BIS ZUM NEUSTART, BRING DICH IN SICHERHEIT! Grund: {reason}",
    fr: None,
};
/// `ExampleProfileName`.
pub const EXAMPLE_PROFILE_NAME: Text = Text {
    key: "ExampleProfileName",
    en: "Example-All-Options",
    de: "Beispiel-Alle-Optionen",
    fr: None,
};
/// `ExampleServerName`.
pub const EXAMPLE_SERVER_NAME: Text = Text {
    key: "ExampleServerName",
    en: "Example server (all options)",
    de: "Beispiel-Server (alle Optionen)",
    fr: None,
};
/// `ExampleAdminPassword`.
pub const EXAMPLE_ADMIN_PASSWORD: Text = Text {
    key: "ExampleAdminPassword",
    en: "change-admin-password",
    de: "Admin-Passwort-hier-aendern",
    fr: None,
};
/// `ExampleServerPassword`.
pub const EXAMPLE_SERVER_PASSWORD: Text = Text {
    key: "ExampleServerPassword",
    en: "Example-Password",
    de: "Beispiel-Passwort",
    fr: None,
};
/// `ExampleRConPassword`.
pub const EXAMPLE_RCON_PASSWORD: Text = Text {
    key: "ExampleRConPassword",
    en: "change-rcon-password",
    de: "RCon-Passwort-hier-aendern",
    fr: None,
};
/// `ExampleWarning15`.
pub const EXAMPLE_WARNING15: Text = Text {
    key: "ExampleWarning15",
    en: "{servername} restarts in 15 minutes. Reason: {reason}",
    de: "{servername} startet in 15 Minuten neu. Grund: {reason}",
    fr: None,
};
/// `ExampleMessageReady`.
pub const EXAMPLE_MESSAGE_READY: Text = Text {
    key: "ExampleMessageReady",
    en: "The gates of {servername} are open!",
    de: "Die Tore von {servername} sind offen!",
    fr: None,
};
/// `ExampleMessageShutdown`.
pub const EXAMPLE_MESSAGE_SHUTDOWN: Text = Text {
    key: "ExampleMessageShutdown",
    en: "{servername} is shutting down. Reason: {reason}",
    de: "{servername} wird heruntergefahren. Grund: {reason}",
    fr: None,
};
/// `ExampleMessageOnline`.
pub const EXAMPLE_MESSAGE_ONLINE: Text = Text {
    key: "ExampleMessageOnline",
    en: "{servername} is online, have fun! ({players}/{max_players} players)",
    de: "{servername} ist online, viel Spaß! ({players}/{max_players} Spieler)",
    fr: None,
};
/// `ExampleDiscordMessage`.
pub const EXAMPLE_DISCORD_MESSAGE: Text = Text {
    key: "ExampleDiscordMessage",
    en: "**{servername}** is online!\nPlayers: {players}/{max_players}\nMap: {map_name}\nStarted: {date_now_human}",
    de: "**{servername}** ist online!\nSpieler: {players}/{max_players}\nKarte: {map_name}\nGestartet: {date_now_human}",
    fr: None,
};
/// `ExampleScriptFileName`.
pub const EXAMPLE_SCRIPT_FILE_NAME: Text = Text {
    key: "ExampleScriptFileName",
    en: "example-after-backup.bat",
    de: "beispiel-nach-backup.bat",
    fr: None,
};
/// `ExampleReadmeFileName`.
pub const EXAMPLE_README_FILE_NAME: Text = Text {
    key: "ExampleReadmeFileName",
    en: "README.txt",
    de: "LIESMICH.txt",
    fr: None,
};
/// `ExampleReadme`.
pub const EXAMPLE_README: Text = Text {
    key: "ExampleReadme",
    en: "Example server save: Example-All-Options\n========================================\n\nThis save shows every server save option filled in once with sensible values. Trebuchet creates it\nonce automatically. To build your own: duplicate it under Server Saves and replace the placeholders.\nIf you delete it, Trebuchet does not create it again.\n\nCHANGE BEFORE THE FIRST START\n- Admin, server and RCon password (they are set to example values).\n- Discord webhooks: enter real URLs, in the profile (Discord) and in the action of the starting sequence.\n  Placeholders are ignored or logged as invalid, the server still starts.\n- Sudo super admins: your Steam ID instead of 76561190000000000.\n- MULTIHOME is off; 192.168.1.10 is only an example (network configuration > Use for MULTIHOME).\n\nHOW IT WORKS TOGETHER\n- Restarts: daily at 06:00 and 18:00 (max. 2 per day, at least 2 h uptime), plus mod/server updates\n  and RequiresRestart.txt in the profile or instance folder.\n- Warnings: 15/5/3/1 minutes before, over RCon (broadcast) and Discord. If nobody is online the server\n  restarts right away. Shortly before the restart the restart message is sent.\n  IMPORTANT: RCon must be on, otherwise no player gets the warnings. A custom stopping sequence\n  would replace the warnings, so it is empty here.\n- Starting sequence: start the server (main action), wait until online, then 'Message to players'\n  (RCon only, greeting in game) and 'Discord webhook' (formatted announcement, e.g. for a public channel).\n  Replace the webhook URL of the action. The profile webhooks (Discord) get the ready, crash and\n  restart messages separately.\n- Ready and shutdown messages go to Discord.\n- Message method broadcast works with every chat mod (popup). totpop shows the popup of Tot ! Chat.\n- Crash: crashed servers are restarted (max. 3 times in 15 min, then a pause and a Discord message).\n  A server that hangs for more than 300 s is stopped (Kill Crashed Servers).\n- Backup on every shutdown to %USERPROFILE%\\Documents\\Conan-Backups\\Example-All-Options,\n  14 daily folders are kept. Afterwards example-after-backup.bat runs (writes script-log.txt).\n- Voice chat completely off (serverVoiceChat=0 + engine voice off).\n- Log filters: default list incl. LogOnlineSubsystemFls=Fatal (stops the voice error flood).\n- Performance: priority 'Above normal', enforced on every refresh.\n- Additional launch argument -nosound (example for your own arguments).\n\nNote: the notification templates for all servers (crash, online, reasons ...) are at the very bottom\nof Server Saves and apply to every profile.\n",
    de: "Beispiel-Server-Save: Beispiel-Alle-Optionen\n============================================\n\nDieses Profil zeigt jede Option der Server-Speicherstände einmal sinnvoll ausgefüllt. Trebuchet legt es\neinmalig automatisch an. Zum Nachbauen: unter Server-Speicherstände duplizieren und die Platzhalter\nanpassen. Wird es gelöscht, legt Trebuchet es nicht erneut an.\n\nVOR DEM ERSTEN START ÄNDERN\n- Admin-, Server- und RCon-Passwort (stehen auf Beispielwerten).\n- Discord-Webhooks: echte URLs eintragen, im Profil (Discord) und in der Aktion der Start-Sequenz.\n  Platzhalter werden ignoriert bzw. als ungültig geloggt, der Server startet trotzdem.\n- Sudo-Super-Admins: deine Steam-ID statt 76561190000000000.\n- MULTIHOME ist aus; 192.168.1.10 ist nur ein Beispiel (Netzwerkkonfiguration > Für MULTIHOME verwenden).\n\nWAS WIE ZUSAMMENSPIELT\n- Neustarts: täglich 06:00 und 18:00 (max. 2 pro Tag, mind. 2 h Laufzeit), dazu Mod-/Server-Updates\n  und RequiresRestart.txt im Profil- oder Instanzordner.\n- Warnmeldungen: 15/5/3/1 Minuten vorher über RCon (broadcast) und Discord. Ist niemand online,\n  wird sofort neu gestartet. Kurz vor dem Neustart kommt die Neustart-Meldung.\n  WICHTIG: RCon muss an sein, sonst erreichen die Warnungen keinen Spieler. Eine eigene Stopp-Sequenz\n  würde die Warnmeldungen ersetzen, deshalb ist sie hier leer.\n- Start-Sequenz: Server starten (Hauptaktion), warten bis online, dann 'Nachricht an Spieler' (nur RCon,\n  Begrüßung im Spiel) und 'Discord-Webhook' (formatierte Ankündigung, z. B. für einen öffentlichen Kanal).\n  Die Webhook-URL der Aktion ersetzen.\n  Die Profil-Webhooks (Discord) bekommen davon getrennt die Bereit-, Absturz- und Neustart-Meldungen.\n- Bereit-/Herunterfahren-Meldung gehen an Discord.\n- Nachrichten-Methode broadcast funktioniert mit jedem Chat-Mod (Popup). totpop zeigt das Popup von Tot ! Chat.\n- Absturz: abgestürzte Server werden neu gestartet (max. 3x in 15 min, dann Pause + Discord-Meldung).\n  Hängt der Server länger als 300 s, wird er beendet (Abgestürzte Server beenden).\n- Backup bei jedem Herunterfahren nach %USERPROFILE%\\Documents\\Conan-Backups\\Beispiel-Alle-Optionen,\n  14 Tagesordner werden behalten. Danach läuft beispiel-nach-backup.bat (schreibt script-log.txt).\n- Voice-Chat komplett aus (serverVoiceChat=0 + Engine-Voice aus).\n- Log-Filter: Standardliste inkl. LogOnlineSubsystemFls=Fatal (unterdrückt die Voice-Fehlerflut).\n- Leistung: Priorität 'Höher als normal', wird bei jeder Aktualisierung erzwungen.\n- Zusätzlicher Startparameter -nosound (Beispiel für eigene Parameter).\n\nHinweis: Die Benachrichtigungs-Vorlagen für alle Server (Absturz, Online, Gründe ...) stehen ganz\nunten in den Server-Speicherständen und gelten für jedes Profil.\n",
    fr: None,
};

impl Text {
    /// The text in `language`, falling back to English like `ResourceManager.GetString` for a missing translation.
    pub fn get(&self, language: crate::localized::UiLanguage) -> &'static str {
        use crate::localized::UiLanguage;
        match language {
            UiLanguage::English => self.en,
            UiLanguage::German => self.de,
            UiLanguage::French => self.fr.unwrap_or(self.en),
        }
    }

    /// The texts of every UI language (`AppConstants.UICultureList`: en, fr, de).
    pub fn all(&self) -> [&'static str; 3] {
        use crate::localized::UiLanguage;
        [self.get(UiLanguage::English), self.get(UiLanguage::French), self.get(UiLanguage::German)]
    }
}
