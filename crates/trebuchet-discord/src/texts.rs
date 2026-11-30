//! The texts of the bot in German and English: the status message (port of `BotTexts.cs`), the answers (port of
//! `BotMessages.cs`), the community log (`BotCommunityTexts`) and the mod update log (`BotModUpdateTexts`). The lines of
//! the audit channel are in [`crate::audit_texts`]. "en" selects English, everything else German, like the original.

use crate::util::format_template;

fn is_english(language: Option<&str>) -> bool {
    language.is_some_and(|l| l.eq_ignore_ascii_case("en"))
}

/// The texts of the status message and the buttons (port of `BotTexts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotTexts {
    /// "Instanz".
    pub instance: &'static str,
    /// Field: state.
    pub state_field: &'static str,
    /// Field: players.
    pub players_field: &'static str,
    /// Field: run time.
    pub uptime_field: &'static str,
    /// Field: what is planned.
    pub planned_field: &'static str,
    /// Field: postponed until.
    pub postponed_field: &'static str,
    /// State online.
    pub state_online: &'static str,
    /// State starting.
    pub state_starting: &'static str,
    /// State stopping.
    pub state_stopping: &'static str,
    /// State stopped.
    pub state_stopped: &'static str,
    /// State crashed.
    pub state_crashed: &'static str,
    /// Planned: restart.
    pub planned_restart: &'static str,
    /// Planned: stop.
    pub planned_stop: &'static str,
    /// Planned: update restart.
    pub planned_update: &'static str,
    /// Button start.
    pub start: &'static str,
    /// Button stop.
    pub stop: &'static str,
    /// Button restart.
    pub restart: &'static str,
    /// Button postpone restart.
    pub postpone_restart: &'static str,
    /// Button postpone stop.
    pub postpone_stop: &'static str,
    /// Button postpone update.
    pub postpone_update: &'static str,
    /// Button release again.
    pub resume: &'static str,
    /// Button cancel restart.
    pub cancel_restart: &'static str,
    /// Button cancel stop.
    pub cancel_stop: &'static str,
    /// Button cancel update.
    pub cancel_update: &'static str,
    /// Button check updates.
    pub check_updates: &'static str,
    /// Footer next to the time of the check.
    pub updated_footer: &'static str,
    /// Title of an old status message after the admin channel moved.
    pub moved_title: &'static str,
    /// Title of an old status message of a server no longer managed.
    pub not_managed_title: &'static str,
}

impl BotTexts {
    /// German (`BotTexts.German`).
    pub const GERMAN: BotTexts = BotTexts {
        instance: "Instanz",
        state_field: "Zustand",
        players_field: "Spieler",
        uptime_field: "Läuft",
        planned_field: "Geplant",
        postponed_field: "Verschoben bis",
        state_online: "🟢 Online",
        state_starting: "🟡 Startet",
        state_stopping: "🟡 Wird gestoppt",
        state_stopped: "🔴 Gestoppt",
        state_crashed: "🔴 Abgestürzt",
        planned_restart: "Neustart",
        planned_stop: "Stopp",
        planned_update: "Update-Neustart",
        start: "Starten",
        stop: "Stoppen",
        restart: "Neustart",
        postpone_restart: "Neustart verschieben",
        postpone_stop: "Stopp verschieben",
        postpone_update: "Update verschieben",
        resume: "Wieder freigeben",
        cancel_restart: "Neustart abbrechen",
        cancel_stop: "Stopp abbrechen",
        cancel_update: "Update abbrechen",
        check_updates: "Updates prüfen",
        updated_footer: "Aktualisiert",
        moved_title: "Der Admin-Kanal wurde gewechselt. Diese Meldung gilt nicht mehr.",
        not_managed_title: "Dieser Server wird nicht mehr vom Bot verwaltet. Diese Meldung gilt nicht mehr.",
    };

    /// English (`BotTexts.English`).
    pub const ENGLISH: BotTexts = BotTexts {
        instance: "Instance",
        state_field: "State",
        players_field: "Players",
        uptime_field: "Running",
        planned_field: "Planned",
        postponed_field: "Postponed until",
        state_online: "🟢 Online",
        state_starting: "🟡 Starting",
        state_stopping: "🟡 Stopping",
        state_stopped: "🔴 Stopped",
        state_crashed: "🔴 Crashed",
        planned_restart: "Restart",
        planned_stop: "Stop",
        planned_update: "Update restart",
        start: "Start",
        stop: "Stop",
        restart: "Restart",
        postpone_restart: "Postpone restart",
        postpone_stop: "Postpone stop",
        postpone_update: "Postpone update",
        resume: "Release again",
        cancel_restart: "Cancel restart",
        cancel_stop: "Cancel stop",
        cancel_update: "Cancel update",
        check_updates: "Check updates",
        updated_footer: "Updated",
        moved_title: "The admin channel was changed. This message is no longer used.",
        not_managed_title: "This server is no longer managed by the bot. This message is no longer used.",
    };

    /// The texts of a language (`For`).
    pub fn for_language(language: Option<&str>) -> &'static BotTexts {
        if is_english(language) { &Self::ENGLISH } else { &Self::GERMAN }
    }
}

/// The answers of the bot to commands, buttons and menus (port of `BotMessages`). Short, no details of the system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotMessages {
    /// The neutral refusal.
    pub no_permission: &'static str,
    /// Cooldown.
    pub wait: &'static str,
    /// Critical limit reached.
    pub critical_limit: &'static str,
    /// A question that ran out.
    pub expired: &'static str,
    /// The question was cancelled.
    pub cancelled: &'static str,
    /// Invalid input.
    pub invalid_input: &'static str,
    /// A server that does not exist for the bot.
    pub unknown_server: &'static str,
    /// An unknown request.
    pub unknown_request: &'static str,
    /// No server.
    pub no_servers: &'static str,
    /// Title of the status answer.
    pub status_title: &'static str,
    /// Resumed.
    pub resumed: &'static str,
    /// A countdown was cancelled.
    pub countdown_cancelled: &'static str,
    /// {0} how long the automatic restarts wait.
    pub countdown_cancelled_held: &'static str,
    /// No countdown to cancel.
    pub nothing_to_cancel: &'static str,
    /// The server is not running.
    pub not_running: &'static str,
    /// The server is already running.
    pub already_running: &'static str,
    /// Nothing pending to postpone.
    pub nothing_pending: &'static str,
    /// Something else is going on.
    pub busy: &'static str,
    /// It failed.
    pub failed: &'static str,
    /// Still running.
    pub running: &'static str,
    /// Placeholder of the minutes menu.
    pub postpone_placeholder: &'static str,
    /// Placeholder of the warning time menu.
    pub delay_placeholder: &'static str,
    /// Button confirm.
    pub confirm: &'static str,
    /// Button cancel.
    pub cancel: &'static str,
    /// {0} minutes.
    pub postponed: &'static str,
    /// {0} minutes, less than asked for.
    pub postponed_limited: &'static str,
    /// The longest postponement is used up.
    pub postpone_limit: &'static str,
    /// {0} server, {1} warning time.
    pub ask_restart: &'static str,
    /// {0} server, {1} warning time.
    pub ask_stop: &'static str,
    /// {0} server.
    pub ask_start: &'static str,
    /// {0} server: with the menu of warning times.
    pub ask_restart_delay: &'static str,
    /// {0} server: with the menu of warning times.
    pub ask_stop_delay: &'static str,
    /// Install updates?
    pub ask_update: &'static str,
    /// Make this the admin channel?
    pub ask_channel: &'static str,
    /// {0} server.
    pub done_restart: &'static str,
    /// {0} server.
    pub done_stop: &'static str,
    /// {0} server.
    pub done_start: &'static str,
    /// Update started.
    pub done_update: &'static str,
    /// {0} mods with an update, {1} the server build text.
    pub done_check_updates: &'static str,
    /// A new server build.
    pub server_new_version: &'static str,
    /// The server is current.
    pub server_current: &'static str,
    /// The admin channel was set.
    pub done_channel: &'static str,
    /// "right away" in a sentence.
    pub now: &'static str,
    /// "Right away" in the menu.
    pub now_choice: &'static str,
    /// {0} minutes.
    pub minutes_format: &'static str,
    /// {0} hours.
    pub hours_format: &'static str,
    /// {0} hours, {1} minutes.
    pub hours_minutes_format: &'static str,
    /// Title of the reason window of a stop, {0} the time.
    pub modal_stop: &'static str,
    /// Title of the reason window of a restart.
    pub modal_restart: &'static str,
    /// Title of the reason window of a postponement.
    pub modal_postpone: &'static str,
    /// The label of the reason field.
    pub reason_label: &'static str,
    /// The placeholder of the reason field.
    pub reason_placeholder: &'static str,
}

impl BotMessages {
    /// German (`BotMessages.German`).
    pub const GERMAN: BotMessages = BotMessages {
        no_permission: crate::authorizer::PUBLIC_DENY_MESSAGE,
        wait: "Bitte kurz warten.",
        critical_limit: "Zu viele kritische Aktionen für diesen Server. Bitte später noch einmal versuchen.",
        expired: "Diese Anfrage ist abgelaufen. Bitte noch einmal starten.",
        cancelled: "Abgebrochen.",
        invalid_input: "Ungültige Eingabe.",
        unknown_server: "Diesen Server gibt es nicht.",
        unknown_request: "Das kenne ich nicht.",
        no_servers: "Keine Server eingerichtet.",
        status_title: "Status",
        resumed: "Die automatischen Neustarts laufen wieder.",
        countdown_cancelled: "Abgebrochen: Der angekündigte Neustart oder Stopp findet nicht statt, die Spieler wurden informiert.",
        countdown_cancelled_held: "Abgebrochen: Der angekündigte Neustart oder Stopp findet nicht statt, die Spieler wurden informiert. Die automatischen Neustarts warten {0}, sonst würde er gleich wieder beginnen.",
        nothing_to_cancel: "Es läuft kein Countdown, der abgebrochen werden könnte.",
        not_running: "Der Server läuft nicht.",
        already_running: "Der Server läuft bereits.",
        nothing_pending: "Es steht nichts an, das verschoben werden könnte.",
        busy: "Gerade nicht möglich, es läuft schon etwas anderes.",
        failed: "Das hat nicht geklappt. Details stehen im Protokoll von Trebuchet.",
        running: "Wird ausgeführt, das dauert etwas. Der Status oben zeigt den Fortschritt.",
        postpone_placeholder: "Um wie viel verschieben?",
        delay_placeholder: "Warnzeit für die Spieler wählen",
        confirm: "Bestätigen",
        cancel: "Abbrechen",
        postponed: "Verschoben um {0}.",
        postponed_limited: "Verschoben um {0}. Das ist die längste Verschiebung, weiter geht es erst nach dem Neustart.",
        postpone_limit: "Die längste Verschiebung ist ausgeschöpft. Es kann erst nach dem Neustart wieder verschoben werden.",
        ask_restart: "Server {0} neu starten? Die Spieler werden {1} vorher gewarnt.",
        ask_stop: "Server {0} stoppen? Die Spieler werden {1} vorher gewarnt.",
        ask_start: "Server {0} starten?",
        ask_restart_delay: "Server {0} neu starten: Wann? Bei einer Wartezeit werden die Spieler vorher gewarnt.",
        ask_stop_delay: "Server {0} stoppen: Wann? Bei einer Wartezeit werden die Spieler vorher gewarnt.",
        ask_update: "Nach Updates suchen und sie installieren?",
        ask_channel: "Diesen Kanal zum Admin-Kanal machen? Der Bot antwortet danach nur noch hier.",
        done_restart: "Neustart von Server {0} gestartet.",
        done_stop: "Stopp von Server {0} gestartet.",
        done_start: "Server {0} wird gestartet.",
        done_update: "Update-Prüfung gestartet.",
        done_check_updates: "Update-Prüfung fertig. Mod-Updates: {0}. Server-Version: {1}. Es wurde nichts installiert.",
        server_new_version: "neue Version verfügbar",
        server_current: "aktuell",
        done_channel: "Dieser Kanal ist jetzt der Admin-Kanal. Die Status-Meldungen erscheinen gleich hier.",
        now: "sofort",
        now_choice: "Sofort",
        minutes_format: "{0} Min",
        hours_format: "{0} Std",
        hours_minutes_format: "{0} Std {1} Min",
        modal_stop: "Stopp ({0}) – Grund",
        modal_restart: "Neustart ({0}) – Grund",
        modal_postpone: "Verschieben um {0} – Grund",
        reason_label: "Grund (kann leer bleiben)",
        reason_placeholder: "z. B. Wartung, Update, Absprache",
    };

    /// English (`BotMessages.English`).
    pub const ENGLISH: BotMessages = BotMessages {
        no_permission: "No permission.",
        wait: "Please wait a moment.",
        critical_limit: "Too many critical actions for this server. Please try again later.",
        expired: "This request has expired. Please start again.",
        cancelled: "Cancelled.",
        invalid_input: "Invalid input.",
        unknown_server: "That server does not exist.",
        unknown_request: "I do not know that.",
        no_servers: "No servers set up.",
        status_title: "Status",
        resumed: "Automatic restarts run again.",
        countdown_cancelled: "Cancelled: the announced restart or stop does not happen, the players were told.",
        countdown_cancelled_held: "Cancelled: the announced restart or stop does not happen, the players were told. The automatic restarts wait {0}, or it would begin again at once.",
        nothing_to_cancel: "No countdown is running that could be cancelled.",
        not_running: "The server is not running.",
        already_running: "The server is already running.",
        nothing_pending: "Nothing is pending that could be postponed.",
        busy: "Not possible right now, something else is going on.",
        failed: "That did not work. Details are in the Trebuchet log.",
        running: "Running, this takes a while. The status above shows the progress.",
        postpone_placeholder: "Postpone by how much?",
        delay_placeholder: "Choose the warning time for the players",
        confirm: "Confirm",
        cancel: "Cancel",
        postponed: "Postponed by {0}.",
        postponed_limited: "Postponed by {0}. That is the longest postponement, it can only go on after the restart.",
        postpone_limit: "The longest postponement is used up. It can only be postponed again after the restart.",
        ask_restart: "Restart server {0}? Players are warned {1} before.",
        ask_stop: "Stop server {0}? Players are warned {1} before.",
        ask_start: "Start server {0}?",
        ask_restart_delay: "Restart server {0}: when? With a delay the players are warned first.",
        ask_stop_delay: "Stop server {0}: when? With a delay the players are warned first.",
        ask_update: "Check for updates and install them?",
        ask_channel: "Make this channel the admin channel? The bot only answers here afterwards.",
        done_restart: "Restart of server {0} started.",
        done_stop: "Stop of server {0} started.",
        done_start: "Server {0} is starting.",
        done_update: "Update check started.",
        done_check_updates: "Update check done. Mod updates: {0}. Server version: {1}. Nothing was installed.",
        server_new_version: "new version available",
        server_current: "up to date",
        done_channel: "This channel is now the admin channel. The status messages appear here shortly.",
        now: "right away",
        now_choice: "Right away",
        minutes_format: "{0} min",
        hours_format: "{0} h",
        hours_minutes_format: "{0} h {1} min",
        modal_stop: "Stop ({0}) – reason",
        modal_restart: "Restart ({0}) – reason",
        modal_postpone: "Postpone by {0} – reason",
        reason_label: "Reason (may stay empty)",
        reason_placeholder: "e.g. maintenance, update, agreed with the team",
    };

    /// The texts of a language (`For`).
    pub fn for_language(language: Option<&str>) -> &'static BotMessages {
        if is_english(language) { &Self::ENGLISH } else { &Self::GERMAN }
    }

    /// "15 Min", "1 Std", "1 Std 30 Min" (`FormatMinutes`).
    pub fn format_minutes(&self, minutes: i32) -> String {
        if minutes < 60 {
            return format_template(self.minutes_format, &[&minutes.to_string()]);
        }
        if minutes % 60 == 0 {
            format_template(self.hours_format, &[&(minutes / 60).to_string()])
        } else {
            format_template(self.hours_minutes_format, &[&(minutes / 60).to_string(), &(minutes % 60).to_string()])
        }
    }
}

/// The texts of the community log: what the players of a server read (port of `BotCommunityTexts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCommunityTexts {
    /// {0} the time text.
    pub countdown_restart: &'static str,
    /// {0} the time text.
    pub countdown_update: &'static str,
    /// {0} the time text.
    pub countdown_stop: &'static str,
    /// {0} "Neustart" or "Stopp", {1} the unix time.
    pub countdown_body: &'static str,
    /// "Neustart".
    pub word_restart: &'static str,
    /// "Stopp".
    pub word_stop: &'static str,
    /// Restarting now.
    pub restarting_title: &'static str,
    /// Restarting now, body.
    pub restarting_body: &'static str,
    /// Stopping now.
    pub stopping_title: &'static str,
    /// Stopping now, body.
    pub stopping_body: &'static str,
    /// The restart is cancelled.
    pub cancelled_restart_title: &'static str,
    /// The restart is cancelled, body.
    pub cancelled_restart_body: &'static str,
    /// The stop is cancelled.
    pub cancelled_stop_title: &'static str,
    /// The stop is cancelled, body.
    pub cancelled_stop_body: &'static str,
    /// The restart was postponed.
    pub postponed_restart_title: &'static str,
    /// The stop was postponed.
    pub postponed_stop_title: &'static str,
    /// {0} the unix time of the new time.
    pub postponed_body: &'static str,
    /// Back online.
    pub online_title: &'static str,
    /// {0} how long it was offline.
    pub online_after_restart_body: &'static str,
    /// {0} how long it was offline.
    pub online_after_stop_body: &'static str,
    /// A server that was started.
    pub started_title: &'static str,
    /// A server that was started, body.
    pub started_body: &'static str,
    /// "1 Minute".
    pub one_minute: &'static str,
    /// {0} minutes.
    pub minutes: &'static str,
    /// {0} hours.
    pub hours_only: &'static str,
    /// {0} hours, {1} minutes.
    pub hours_minutes: &'static str,
    /// {0} minutes, {1} seconds.
    pub minutes_seconds: &'static str,
    /// {0} seconds.
    pub seconds_only: &'static str,
}

impl BotCommunityTexts {
    /// German.
    pub const GERMAN: BotCommunityTexts = BotCommunityTexts {
        countdown_restart: "⏰ Der Server startet in {0} neu",
        countdown_update: "⏰ Der Server startet in {0} für ein Update neu",
        countdown_stop: "⏰ Der Server wird in {0} gestoppt",
        countdown_body: "Bitte sucht euch rechtzeitig einen sicheren Ort und loggt euch aus.\n{0} um <t:{1}:t> Uhr (<t:{1}:R>).",
        word_restart: "Neustart",
        word_stop: "Stopp",
        restarting_title: "🔄 Der Server startet jetzt neu",
        restarting_body: "Bis gleich – sobald er wieder da ist, steht es hier.",
        stopping_title: "⏹️ Der Server wird jetzt gestoppt",
        stopping_body: "Er bleibt vorerst aus – sobald er wieder da ist, steht es hier.",
        cancelled_restart_title: "✅ Der Neustart fällt aus",
        cancelled_restart_body: "Der angekündigte Neustart findet nicht statt – der Server bleibt online.",
        cancelled_stop_title: "✅ Der Stopp fällt aus",
        cancelled_stop_body: "Der angekündigte Stopp findet nicht statt – der Server bleibt online.",
        postponed_restart_title: "⏸️ Der Neustart wurde verschoben",
        postponed_stop_title: "⏸️ Der Stopp wurde verschoben",
        postponed_body: "Neuer Zeitpunkt: <t:{0}:t> Uhr (<t:{0}:R>).\nKurz vorher melden wir uns noch einmal.",
        online_title: "🟢 Der Server ist wieder online",
        online_after_restart_body: "Der Neustart ist durch – ihr könnt euch wieder einloggen.\n**Offline:** {0}",
        online_after_stop_body: "Ihr könnt euch wieder einloggen.\n**Offline:** {0}",
        started_title: "🟢 Der Server ist online",
        started_body: "Der Server wurde gestartet – ihr könnt euch jetzt einloggen.",
        one_minute: "1 Minute",
        minutes: "{0} Minuten",
        hours_only: "{0} Std.",
        hours_minutes: "{0} Std. {1} Min.",
        minutes_seconds: "{0} Min. {1} Sek.",
        seconds_only: "{0} Sek.",
    };

    /// English.
    pub const ENGLISH: BotCommunityTexts = BotCommunityTexts {
        countdown_restart: "⏰ The server restarts in {0}",
        countdown_update: "⏰ The server restarts for an update in {0}",
        countdown_stop: "⏰ The server stops in {0}",
        countdown_body: "Please find a safe place and log out in time.\n{0} at <t:{1}:t> (<t:{1}:R>).",
        word_restart: "Restart",
        word_stop: "Stop",
        restarting_title: "🔄 The server restarts now",
        restarting_body: "See you soon – when it is back, you will read it here.",
        stopping_title: "⏹️ The server stops now",
        stopping_body: "It stays down for now – when it is back, you will read it here.",
        cancelled_restart_title: "✅ The restart is cancelled",
        cancelled_restart_body: "The announced restart does not happen – the server stays online.",
        cancelled_stop_title: "✅ The stop is cancelled",
        cancelled_stop_body: "The announced stop does not happen – the server stays online.",
        postponed_restart_title: "⏸️ The restart was postponed",
        postponed_stop_title: "⏸️ The stop was postponed",
        postponed_body: "New time: <t:{0}:t> (<t:{0}:R>).\nWe will remind you shortly before.",
        online_title: "🟢 The server is back online",
        online_after_restart_body: "The restart is done – you can log in again.\n**Offline:** {0}",
        online_after_stop_body: "You can log in again.\n**Offline:** {0}",
        started_title: "🟢 The server is online",
        started_body: "The server has started – you can log in now.",
        one_minute: "1 minute",
        minutes: "{0} minutes",
        hours_only: "{0} h",
        hours_minutes: "{0} h {1} min",
        minutes_seconds: "{0} min {1} s",
        seconds_only: "{0} s",
    };

    /// The texts of a language.
    pub fn for_language(language: Option<&str>) -> &'static BotCommunityTexts {
        if is_english(language) { &Self::ENGLISH } else { &Self::GERMAN }
    }

    /// "1 Min. 20 Sek.", "45 Sek.", "1 Std. 5 Min.": how long the server was offline (`Duration`).
    pub fn duration(&self, span: chrono::TimeDelta) -> String {
        let seconds = (span.num_milliseconds().max(0) as f64 / 1000.0).round_ties_even() as i64;
        let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        if hours > 0 {
            return if minutes == 0 {
                format_template(self.hours_only, &[&hours.to_string()])
            } else {
                format_template(self.hours_minutes, &[&hours.to_string(), &minutes.to_string()])
            };
        }
        if minutes > 0 {
            return format_template(self.minutes_seconds, &[&minutes.to_string(), &rest.to_string()]);
        }
        format_template(self.seconds_only, &[&rest.to_string()])
    }

    /// "30 Minuten", "1 Minute" (`MinutesText`).
    pub fn minutes_text(&self, minutes: i32) -> String {
        if minutes <= 1 { self.one_minute.to_string() } else { format_template(self.minutes, &[&minutes.to_string()]) }
    }
}

/// The texts of the mod update messages (port of `BotModUpdateTexts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotModUpdateTexts {
    /// {0} the name of the mod.
    pub title: &'static str,
    /// {0} the unix time of the update.
    pub updated: &'static str,
    /// The header of the notes.
    pub notes_header: &'static str,
    /// No notes.
    pub no_notes: &'static str,
    /// {0} the link to all change notes.
    pub all_notes: &'static str,
    /// The title of the message listing the rest.
    pub more_title: &'static str,
}

impl BotModUpdateTexts {
    /// German.
    pub const GERMAN: BotModUpdateTexts = BotModUpdateTexts {
        title: "🔄 Update für Mod: {0}",
        updated: "Aktualisiert <t:{0}:f> (<t:{0}:R>)",
        notes_header: "**Patch-Notes:**",
        no_notes: "*Der Autor hat keine Patch-Notes hinterlegt.*",
        all_notes: "[Alle Änderungsnotizen]({0})",
        more_title: "🔄 Weitere Mod-Updates",
    };

    /// English.
    pub const ENGLISH: BotModUpdateTexts = BotModUpdateTexts {
        title: "🔄 Update for mod: {0}",
        updated: "Updated <t:{0}:f> (<t:{0}:R>)",
        notes_header: "**Patch notes:**",
        no_notes: "*The author left no patch notes.*",
        all_notes: "[All change notes]({0})",
        more_title: "🔄 More mod updates",
    };

    /// The texts of a language.
    pub fn for_language(language: Option<&str>) -> &'static BotModUpdateTexts {
        if is_english(language) { &Self::ENGLISH } else { &Self::GERMAN }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn minutes_and_durations() {
        let de = &BotMessages::GERMAN;
        assert_eq!(de.format_minutes(15), "15 Min");
        assert_eq!(de.format_minutes(60), "1 Std");
        assert_eq!(de.format_minutes(90), "1 Std 30 Min");
        assert_eq!(BotMessages::ENGLISH.format_minutes(90), "1 h 30 min");
        let c = &BotCommunityTexts::GERMAN;
        assert_eq!(c.duration(TimeDelta::seconds(80)), "1 Min. 20 Sek.");
        assert_eq!(c.duration(TimeDelta::seconds(45)), "45 Sek.");
        assert_eq!(c.duration(TimeDelta::seconds(3900)), "1 Std. 5 Min.");
        assert_eq!(c.duration(TimeDelta::seconds(7200)), "2 Std.");
        assert_eq!(c.duration(TimeDelta::seconds(-5)), "0 Sek.");
        assert_eq!(c.minutes_text(1), "1 Minute");
        assert_eq!(c.minutes_text(30), "30 Minuten");
        assert_eq!(BotTexts::for_language(Some("EN")).start, "Start");
        assert_eq!(BotTexts::for_language(Some("fr")).start, "Starten");
    }
}
