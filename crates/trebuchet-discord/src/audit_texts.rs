//! The lines of the audit channel in plain words, in the language of the bot (port of `BotAuditTexts.cs`): who asked for
//! what, for which server, and how it ended. The technical values of the audit log (`instance=0 step=Confirm`,
//! `Done under way`) are translated here. Nothing is passed through that could carry a mention, a link or a token.

use crate::audit::{BotAuditEntry, BotAuditResult};
use crate::command::BotCommand;
use crate::connection::DiscordBotProblem;
use crate::input_rules::sanitize_for_log;
use crate::status_message::{BotServerState, state_text};
use crate::texts::{BotMessages, BotTexts};
use crate::util::format_template;
use regex::Regex;
use std::sync::LazyLock;

/// The texts of the audit channel (port of `BotAuditTexts`).
#[derive(Debug)]
pub struct BotAuditTexts {
    asked: &'static str,
    confirmed: &'static str,
    chose_time: &'static str,
    done: &'static str,
    failed: &'static str,
    denied: &'static str,
    throttled: &'static str,
    cancelled: &'static str,
    locked_out: &'static str,
    state_change: &'static str,
    /// The bot is connected.
    pub connected: &'static str,
    problem_format: &'static str,
    trebuchet_update: &'static str,
    server_named: &'static str,
    server_numbered: &'static str,
    warning: &'static str,
    later: &'static str,
    reason: &'static str,
    unknown_request: &'static str,
    old_question: &'static str,
    busy_format: &'static str,
    error_format: &'static str,
    finished_format: &'static str,
    finished_ok: &'static str,
    servers_format: &'static str,
    mod_updates: &'static str,
    server_update: &'static str,
    updates_and: &'static str,
    no_updates: &'static str,
    actions: [&'static str; 10],
    phrases: &'static [(&'static str, &'static str)],
    problems: [&'static str; 9],
}

const GERMAN_PHRASES: &[(&str, &str)] = &[
    ("Done", ""),
    ("Done under way", "läuft jetzt"),
    ("NotRunning", "der Server läuft nicht"),
    ("NotRunning starting", "der Server startet gerade erst"),
    ("AlreadyRunning", "der Server läuft schon"),
    ("NothingPending", "es ist nichts geplant, das sich verschieben lässt"),
    ("stopping", "der Server wird gerade gestoppt"),
    ("starting", "der Server startet gerade"),
    ("save in use by another instance", "der Speicherstand wird von einer anderen Instanz benutzt"),
    ("a start, update or download runs", "ein Start, Update oder Download läuft"),
    ("sequence running", "eine Abfolge (Sequenz) läuft"),
    ("restart under way", "ein Neustart läuft schon"),
    ("invalid minutes", "ungültige Minutenangabe"),
    ("invalid delay", "ungültige Wartezeit"),
    ("invalid instance", "ungültige Instanz"),
    ("instance not installed", "die Instanz ist nicht installiert"),
    ("no save selected", "der gewählte Speicherstand ist nicht (mehr) da"),
    ("no mod list selected", "die gewählte Modliste ist nicht (mehr) da"),
    ("updates are switched off in the settings", "Updates sind in den Einstellungen abgeschaltet"),
    ("update failed", "das Update ist fehlgeschlagen"),
    ("the update check failed", "die Prüfung auf Updates ist fehlgeschlagen"),
    ("Steam did not answer", "Steam hat nicht geantwortet"),
    ("cancelled", "abgebrochen"),
    ("the launcher did not answer", "der Launcher hat nicht geantwortet"),
    ("the launcher could not do it", "der Launcher konnte es nicht ausführen"),
    ("no result", "es kam kein Ergebnis"),
    ("exception", "unerwarteter Fehler"),
    ("error", "unerwarteter Fehler"),
    ("not an action", "keine gültige Aktion"),
    ("running", "dauert länger und läuft im Hintergrund weiter"),
    ("finished with an error", "im Hintergrund mit einem Fehler beendet"),
    ("admin channel set", "dieser Kanal ist jetzt der Admin-Kanal"),
    ("Cooldown", "zu viele Befehle kurz hintereinander"),
    ("CriticalLimit", "zu viele kritische Aktionen in kurzer Zeit"),
    ("PostponeLimit", "die längste erlaubte Verschiebung ist erreicht"),
    ("not acknowledged in time, nothing done", "Discord hat die Anfrage zu spät bestätigt, es wurde nichts getan"),
];

const ENGLISH_PHRASES: &[(&str, &str)] = &[
    ("Done", ""),
    ("Done under way", "under way"),
    ("NotRunning", "the server is not running"),
    ("NotRunning starting", "the server is only just starting"),
    ("AlreadyRunning", "the server already runs"),
    ("NothingPending", "nothing is planned that could be postponed"),
    ("stopping", "the server is stopping"),
    ("starting", "the server is starting"),
    ("save in use by another instance", "the save is in use by another instance"),
    ("a start, update or download runs", "a start, update or download runs"),
    ("sequence running", "a sequence runs"),
    ("restart under way", "a restart is already under way"),
    ("invalid minutes", "invalid number of minutes"),
    ("invalid delay", "invalid waiting time"),
    ("invalid instance", "invalid instance"),
    ("instance not installed", "the instance is not installed"),
    ("no save selected", "the chosen save is not there (any more)"),
    ("no mod list selected", "the chosen mod list is not there (any more)"),
    ("updates are switched off in the settings", "updates are switched off in the settings"),
    ("update failed", "the update failed"),
    ("the update check failed", "the update check failed"),
    ("Steam did not answer", "Steam did not answer"),
    ("cancelled", "cancelled"),
    ("the launcher did not answer", "the launcher did not answer"),
    ("the launcher could not do it", "the launcher could not do it"),
    ("no result", "there was no result"),
    ("exception", "unexpected error"),
    ("error", "unexpected error"),
    ("not an action", "not a valid action"),
    ("running", "takes longer and goes on in the background"),
    ("finished with an error", "ended with an error in the background"),
    ("admin channel set", "this channel is now the admin channel"),
    ("Cooldown", "too many commands in a row"),
    ("CriticalLimit", "too many critical actions in a short time"),
    ("PostponeLimit", "the longest allowed postponement is reached"),
    ("not acknowledged in time, nothing done", "Discord did not get the answer in time, nothing was done"),
];

static PAIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(instance|minutes|delay|step|code)=(\w+)").expect("pair"));
static UPDATE_RESULT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^mods=(\d+) server=(True|False)$").expect("updates"));
static SERVER_COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+) servers$").expect("servers"));

impl BotAuditTexts {
    /// German.
    pub const GERMAN: BotAuditTexts = BotAuditTexts {
        asked: "🔔 {2} fragt an: {0}",
        confirmed: "👍 {2} bestätigt: {0}",
        chose_time: "🕒 {2} wählt die Zeit: {0}",
        done: "✅ Erledigt: {0}{1} (von {2})",
        failed: "❌ Hat nicht geklappt: {0}{1} (von {2})",
        denied: "🚫 Abgelehnt: {0} (von {2}). Der genaue Grund steht im Protokoll auf dem Rechner.",
        throttled: "⏳ Gebremst: {0}{1} (von {2})",
        cancelled: "↩️ Abgebrochen: {0} (von {2})",
        locked_out: "🔒 Gesperrt: {0} hat zu viele abgelehnte Anfragen gesendet und ist vorübergehend gesperrt.",
        state_change: "🔄 Server {0} (Instanz {1}): {2} → {3}",
        connected: "🟢 Der Discord-Bot ist verbunden.",
        problem_format: "⚠️ Der Discord-Bot hat ein Problem: {0}",
        trebuchet_update: "⬆️ Trebuchet {0} ist verfügbar (läuft: {1}). Installieren am Server-Rechner; laufende Server laufen dabei weiter.",
        server_named: "Server {0} (Instanz {1})",
        server_numbered: "Server {0}",
        warning: "Vorwarnung {0}",
        later: "um {0}",
        reason: "Grund: {0}",
        unknown_request: "Unbekannte Anfrage",
        old_question: "Rückfrage, die abgelaufen oder nicht von diesem Nutzer ist",
        busy_format: "gerade nicht möglich, {0}",
        error_format: "{0}",
        finished_format: "im Hintergrund beendet: {0}",
        finished_ok: "im Hintergrund beendet",
        servers_format: "{0} Server angezeigt",
        mod_updates: "{0} Mod-Update(s) gefunden",
        server_update: "Update für den Server gefunden",
        updates_and: " und ",
        no_updates: "keine Updates gefunden",
        actions: [
            "Status anzeigen",
            "Geplante Aktion verschieben",
            "Verschiebung aufheben",
            "Countdown abbrechen",
            "Server neu starten",
            "Server stoppen",
            "Server starten",
            "Updates installieren",
            "Nach Updates suchen",
            "Admin-Kanal festlegen",
        ],
        phrases: GERMAN_PHRASES,
        problems: [
            "",
            "Es ist kein Bot-Token hinterlegt.",
            "Die Einstellungen sind unvollständig oder ungültig.",
            "Der Token wird schon von einem anderen Trebuchet benutzt.",
            "Die Anmeldung bei Discord ist fehlgeschlagen.",
            "Der Discord-Server wurde nicht gefunden.",
            "Die Verbindung zu Discord ist abgebrochen.",
            "Unbekannter Fehler.",
            "Die Slash-Befehle konnten nicht angelegt werden (Einladung ohne applications.commands?).",
        ],
    };

    /// English.
    pub const ENGLISH: BotAuditTexts = BotAuditTexts {
        asked: "🔔 {2} asks: {0}",
        confirmed: "👍 {2} confirms: {0}",
        chose_time: "🕒 {2} picks the time: {0}",
        done: "✅ Done: {0}{1} (by {2})",
        failed: "❌ Did not work: {0}{1} (by {2})",
        denied: "🚫 Refused: {0} (by {2}). The exact reason is in the log file on the computer.",
        throttled: "⏳ Slowed down: {0}{1} (by {2})",
        cancelled: "↩️ Cancelled: {0} (by {2})",
        locked_out: "🔒 Locked out: {0} sent too many refused requests and is locked for a while.",
        state_change: "🔄 Server {0} (instance {1}): {2} → {3}",
        connected: "🟢 The Discord bot is connected.",
        problem_format: "⚠️ The Discord bot has a problem: {0}",
        trebuchet_update: "⬆️ Trebuchet {0} is available (running: {1}). Install it on the server computer; running servers keep running.",
        server_named: "Server {0} (instance {1})",
        server_numbered: "Server {0}",
        warning: "warning {0}",
        later: "by {0}",
        reason: "reason: {0}",
        unknown_request: "Unknown request",
        old_question: "Question that expired or belongs to another user",
        busy_format: "not possible right now, {0}",
        error_format: "{0}",
        finished_format: "finished in the background: {0}",
        finished_ok: "finished in the background",
        servers_format: "{0} server(s) shown",
        mod_updates: "{0} mod update(s) found",
        server_update: "update for the server found",
        updates_and: " and ",
        no_updates: "no updates found",
        actions: [
            "Show status",
            "Postpone the planned action",
            "Release the postponement",
            "Cancel the countdown",
            "Restart server",
            "Stop server",
            "Start server",
            "Install updates",
            "Check for updates",
            "Set the admin channel",
        ],
        phrases: ENGLISH_PHRASES,
        problems: [
            "",
            "No bot token is stored.",
            "The settings are incomplete or invalid.",
            "The token is already used by another Trebuchet.",
            "The login to Discord failed.",
            "The Discord server was not found.",
            "The connection to Discord was lost.",
            "Unknown error.",
            "The slash commands could not be created (invite without applications.commands?).",
        ],
    };

    /// The texts of a language.
    pub fn for_language(language: Option<&str>) -> &'static BotAuditTexts {
        if language.is_some_and(|l| l.eq_ignore_ascii_case("en")) { &Self::ENGLISH } else { &Self::GERMAN }
    }

    fn phrase(&self, key: &str) -> Option<&'static str> {
        self.phrases.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }

    fn action(&self, command: BotCommand) -> &'static str {
        let index = BotCommand::ALL.iter().position(|c| *c == command).unwrap_or(0);
        self.actions[index]
    }

    /// The line for an entry, empty when it adds nothing (the click on "Cancel" is told by its own entry) (`Format`).
    pub fn format(&self, entry: &BotAuditEntry, server_name: Option<&str>, language: Option<&str>) -> String {
        let who = format!("<@{}>", entry.user_id);
        let request = Parameters::read(&entry.parameters);
        if entry.result == BotAuditResult::LockedOut {
            return format_template(self.locked_out, &[&who]);
        }
        if entry.result == BotAuditResult::Allowed && request.step.as_deref() == Some("Cancel") {
            return String::new();
        }
        let what = self.what(entry, &request, server_name, language);
        let outcome = self.describe(Some(&entry.detail));
        let mut tail = if outcome.is_empty() { String::new() } else { format!(" – {outcome}") };
        let template = match entry.result {
            BotAuditResult::Allowed => match request.step.as_deref() {
                Some("Confirm" | "Reason") => self.confirmed,
                Some("PostponeChoice") => self.chose_time,
                _ => self.asked,
            },
            BotAuditResult::Executed => self.done,
            BotAuditResult::Failed => self.failed,
            BotAuditResult::Denied => self.denied,
            BotAuditResult::Throttled => self.throttled,
            BotAuditResult::Cancelled => self.cancelled,
            BotAuditResult::LockedOut => self.asked,
        };
        // The exact reason of a refusal is for the log file only.
        if entry.result == BotAuditResult::Denied {
            tail.clear();
        }
        format_template(template, &[&what, &tail, &who])
    }

    fn what(
        &self,
        entry: &BotAuditEntry,
        request: &Parameters,
        server_name: Option<&str>,
        language: Option<&str>,
    ) -> String {
        if request.code.is_some() {
            return self.old_question.to_string();
        }
        let Some(command) = entry.command else {
            return self.unknown_request.to_string();
        };
        let mut text = self.action(command).to_string();
        if let Some(instance) = request.instance {
            let server = match server_name.filter(|n| !n.trim().is_empty()) {
                None => format_template(self.server_numbered, &[&instance.to_string()]),
                Some(name) => format_template(self.server_named, &[name, &instance.to_string()]),
            };
            text.push_str(": ");
            text.push_str(&server);
        }
        let messages = BotMessages::for_language(language);
        if let Some(minutes) = request.minutes.or(request.delay).filter(|m| *m > 0) {
            let template = if command == BotCommand::Postpone { self.later } else { self.warning };
            let shown = messages.format_minutes(minutes.min(24 * 60) as i32);
            text.push_str(", ");
            text.push_str(&format_template(template, &[&shown]));
        }
        if let Some(reason) = request.reason.as_deref().filter(|r| !r.is_empty()) {
            text.push_str(", ");
            text.push_str(&format_template(self.reason, &[reason]));
        }
        text
    }

    /// The outcome as the audit log has it ("Busy stopping", "Done mods=2 server=False", "CriticalLimit") in words
    /// (`Describe`). A text this class does not know is shown as it is (cleaned).
    pub fn describe(&self, detail: Option<&str>) -> String {
        let text = detail.unwrap_or("").trim();
        if text.is_empty() {
            return String::new();
        }
        if let Some(known) = self.phrase(text) {
            return known.to_string();
        }
        let (head, rest) = match text.find(' ') {
            None => (text, ""),
            Some(space) => (&text[..space], text[space + 1..].trim()),
        };
        if text.starts_with("finished with an error") {
            return self.phrase("finished with an error").unwrap_or_default().to_string();
        }
        if head == "finished" && !rest.is_empty() {
            let inner = self.describe(Some(rest));
            return if inner.is_empty() {
                self.finished_ok.to_string()
            } else {
                format_template(self.finished_format, &[&inner])
            };
        }
        if head == "Done"
            && let Some(updates) = UPDATE_RESULT.captures(rest)
        {
            return self.updates(updates[1].parse().unwrap_or(0), &updates[2] == "True");
        }
        if matches!(head, "Done" | "NotRunning" | "AlreadyRunning" | "NothingPending") && !rest.is_empty() {
            let more = self.describe(Some(rest));
            let start = self.phrase(head).unwrap_or(head);
            return if more.is_empty() {
                start.to_string()
            } else if start.is_empty() {
                more
            } else {
                format!("{start}: {more}")
            };
        }
        if head == "Busy" && !rest.is_empty() {
            return format_template(self.busy_format, &[&self.describe(Some(rest))]);
        }
        if head == "Failed" && !rest.is_empty() {
            return format_template(self.error_format, &[&self.describe(Some(rest))]);
        }
        if let Some(count) = SERVER_COUNT.captures(text) {
            return format_template(self.servers_format, &[&count[1]]);
        }
        sanitize_for_log(Some(text))
    }

    fn updates(&self, mods: i64, server: bool) -> String {
        let mut parts = Vec::new();
        if mods > 0 {
            parts.push(format_template(self.mod_updates, &[&mods.to_string()]));
        }
        if server {
            parts.push(self.server_update.to_string());
        }
        if parts.is_empty() { self.no_updates.to_string() } else { parts.join(self.updates_and) }
    }

    /// A server changed its state: told in words, with the name of the server (`StateChanged`).
    pub fn state_changed(
        &self,
        name: Option<&str>,
        instance: i32,
        before: BotServerState,
        after: BotServerState,
        states: &BotTexts,
    ) -> String {
        let shown = name.filter(|n| !n.trim().is_empty()).map_or_else(|| instance.to_string(), str::to_string);
        format_template(
            self.state_change,
            &[&shown, &instance.to_string(), state_text(before, states), state_text(after, states)],
        )
    }

    /// A newer Trebuchet is offered on the computer of the servers (new in Rust).
    pub fn trebuchet_update_text(&self, version: &str, running: &str) -> String {
        format_template(self.trebuchet_update, &[version, running])
    }

    /// What is wrong with the bot, in words (`ProblemText`).
    pub fn problem_text(&self, problem: DiscordBotProblem) -> String {
        let index = match problem {
            DiscordBotProblem::None => 0,
            DiscordBotProblem::NoToken => 1,
            DiscordBotProblem::InvalidSettings => 2,
            DiscordBotProblem::TokenInUse => 3,
            DiscordBotProblem::LoginFailed => 4,
            DiscordBotProblem::GuildNotFound => 5,
            DiscordBotProblem::ConnectionLost => 6,
            DiscordBotProblem::Unknown => 7,
            DiscordBotProblem::CommandsNotRegistered => 8,
        };
        let text = if index == 0 { problem.to_string() } else { self.problems[index].to_string() };
        format_template(self.problem_format, &[&text])
    }
}

/// The values of the request of an entry (`instance=0 minutes=5 reason=… step=Confirm`).
#[derive(Debug, Default)]
struct Parameters {
    instance: Option<i32>,
    minutes: Option<i64>,
    delay: Option<i64>,
    reason: Option<String>,
    step: Option<String>,
    code: Option<String>,
}

impl Parameters {
    fn read(text: &str) -> Self {
        let mut all = text;
        let mut parameters = Parameters::default();
        // The reason is free text and comes last of the request.
        if let Some(at) = all.find("reason=") {
            parameters.reason = Some(all[at + 7..].trim().to_string());
            all = &all[..at];
        }
        for pair in PAIR.captures_iter(all) {
            let value = &pair[2];
            let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
            match &pair[1] {
                "instance" if digits => parameters.instance = value.parse().ok().or(parameters.instance),
                "minutes" if digits => parameters.minutes = value.parse().ok().or(parameters.minutes),
                "delay" if digits => parameters.delay = value.parse().ok().or(parameters.delay),
                "step" => parameters.step = Some(value.to_string()),
                "code" => parameters.code = Some(value.to_string()),
                _ => {}
            }
        }
        parameters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::tests::*;
    use chrono::Utc;

    fn entry(result: BotAuditResult, parameters: &str, detail: &str, command: Option<BotCommand>) -> BotAuditEntry {
        BotAuditEntry {
            time: Utc::now(),
            result,
            user_id: OPERATOR,
            user_name: "x".into(),
            guild_id: GUILD,
            channel_id: CHANNEL,
            command,
            parameters: parameters.into(),
            detail: detail.into(),
        }
    }

    #[test]
    fn a_newer_trebuchet_is_told_with_both_versions() {
        let de = BotAuditTexts::GERMAN.trebuchet_update_text("0.10.15", "0.10.14");
        assert!(de.contains("Trebuchet 0.10.15 ist verfügbar (läuft: 0.10.14)"), "{de}");
        let en = BotAuditTexts::ENGLISH.trebuchet_update_text("0.10.15", "0.10.14");
        assert!(en.contains("Trebuchet 0.10.15 is available (running: 0.10.14)"), "{en}");
    }

    #[test]
    fn lines_in_plain_words() {
        let de = &BotAuditTexts::GERMAN;
        let en = &BotAuditTexts::ENGLISH;
        let blacki = "blacki Dev Server";
        let mention = format!("<@{OPERATOR}>");
        let start = Some(BotCommand::Start);
        let stop = Some(BotCommand::Stop);
        let de_ = Some("de");
        assert_eq!(
            de.format(&entry(BotAuditResult::Allowed, "instance=0", "", start), Some(blacki), de_),
            format!("🔔 {mention} fragt an: Server starten: Server {blacki} (Instanz 0)")
        );
        assert_eq!(
            de.format(&entry(BotAuditResult::Allowed, "instance=0 step=Confirm", "", start), Some(blacki), de_),
            format!("👍 {mention} bestätigt: Server starten: Server {blacki} (Instanz 0)")
        );
        assert_eq!(
            de.format(
                &entry(BotAuditResult::Executed, "instance=0 step=Confirm", "Done under way", start),
                Some(blacki),
                de_
            ),
            format!("✅ Erledigt: Server starten: Server {blacki} (Instanz 0) – läuft jetzt (von {mention})")
        );
        assert_eq!(
            de.format(
                &entry(BotAuditResult::Allowed, "instance=0 minutes=5 step=PostponeChoice", "", stop),
                Some(blacki),
                de_
            ),
            format!("🕒 {mention} wählt die Zeit: Server stoppen: Server {blacki} (Instanz 0), Vorwarnung 5 Min")
        );
        assert_eq!(
            de.format(
                &entry(
                    BotAuditResult::Executed,
                    "instance=0 minutes=90 reason=Wartung am Abend",
                    "Done",
                    Some(BotCommand::Postpone)
                ),
                Some(blacki),
                de_
            ),
            format!(
                "✅ Erledigt: Geplante Aktion verschieben: Server {blacki} (Instanz 0), um 1 Std 30 Min, Grund: Wartung am Abend (von {mention})"
            )
        );
        let check = Some(BotCommand::CheckUpdates);
        assert_eq!(
            de.format(
                &entry(BotAuditResult::Executed, "instance=0", "Done mods=0 server=False", check),
                Some(blacki),
                de_
            ),
            format!(
                "✅ Erledigt: Nach Updates suchen: Server {blacki} (Instanz 0) – keine Updates gefunden (von {mention})"
            )
        );
        assert!(
            de.format(
                &entry(BotAuditResult::Executed, "instance=0", "Done mods=2 server=True", check),
                Some(blacki),
                de_
            )
            .contains("2 Mod-Update(s) gefunden und Update für den Server gefunden")
        );
        assert_eq!(
            de.format(&entry(BotAuditResult::Executed, "", "3 servers", Some(BotCommand::Status)), None, de_),
            format!("✅ Erledigt: Status anzeigen – 3 Server angezeigt (von {mention})")
        );
        assert_eq!(de.describe(Some("NotRunning")), "der Server läuft nicht");
        assert_eq!(de.describe(Some("AlreadyRunning")), "der Server läuft schon");
        assert_eq!(
            de.describe(Some("Busy save in use by another instance")),
            "gerade nicht möglich, der Speicherstand wird von einer anderen Instanz benutzt"
        );
        assert_eq!(de.describe(Some("Failed Steam did not answer")), "Steam hat nicht geantwortet");
        assert_eq!(de.describe(Some("finished Done")), "im Hintergrund beendet");
        assert_eq!(
            de.describe(Some("finished Failed update failed")),
            "im Hintergrund beendet: das Update ist fehlgeschlagen"
        );
        assert_eq!(
            de.describe(Some("finished with an error (InvalidOperationException)")),
            "im Hintergrund mit einem Fehler beendet"
        );
        assert_eq!(de.describe(Some("something new")), "something new");
        assert_eq!(de.describe(Some("")), "");
        assert!(
            de.format(&entry(BotAuditResult::Allowed, "code=Confirm", "", Some(BotCommand::Status)), None, de_)
                .ends_with("Rückfrage, die abgelaufen oder nicht von diesem Nutzer ist")
        );
        assert!(
            !de.format(&entry(BotAuditResult::Failed, "tb1:ok:secretnonce", "x", None), None, de_)
                .contains("secretnonce")
        );
        assert_eq!(
            en.format(
                &entry(BotAuditResult::Executed, "instance=0 minutes=1 step=Confirm", "Done under way", stop),
                Some(blacki),
                Some("en")
            ),
            format!("✅ Done: Stop server: Server {blacki} (instance 0), warning 1 min – under way (by {mention})")
        );
        assert_eq!(
            en.format(&entry(BotAuditResult::Denied, "", "WrongChannel", Some(BotCommand::Status)), None, Some("en")),
            format!("🚫 Refused: Show status (by {mention}). The exact reason is in the log file on the computer.")
        );
        assert_eq!(
            de.state_changed(Some(blacki), 0, BotServerState::Stopped, BotServerState::Starting, &BotTexts::GERMAN),
            format!("🔄 Server {blacki} (Instanz 0): 🔴 Gestoppt → 🟡 Startet")
        );
        assert_eq!(
            en.state_changed(None, 1, BotServerState::Starting, BotServerState::Online, &BotTexts::ENGLISH),
            "🔄 Server 1 (instance 1): 🟡 Starting → 🟢 Online"
        );
        assert_eq!(
            de.problem_text(DiscordBotProblem::TokenInUse),
            "⚠️ Der Discord-Bot hat ein Problem: Der Token wird schon von einem anderen Trebuchet benutzt."
        );
        assert_eq!(de.format(&entry(BotAuditResult::Allowed, "instance=0 step=Cancel", "", stop), None, de_), "");
    }
}
