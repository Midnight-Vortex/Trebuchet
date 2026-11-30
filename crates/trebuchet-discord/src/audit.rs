//! The record of everything the bot was asked and did, allowed or refused (port of `BotAuditLog.cs`): one file per month
//! (`logs/discord-bot-audit-<yyyyMM>.log`), only appended to, one line per entry. Texts that come from Discord are cleaned
//! so nobody can fake a line. It never holds the token.

use crate::command::BotCommand;
use crate::input_rules::sanitize_for_log;
use crate::token::redactor;
use crate::util::UtcTime;
use std::collections::VecDeque;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// How an entry ended (port of `BotAuditResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotAuditResult {
    /// Let through the gate.
    Allowed,
    /// Refused.
    Denied,
    /// Too fast or too often.
    Throttled,
    /// The user is locked out now.
    LockedOut,
    /// Done.
    Executed,
    /// Did not work.
    Failed,
    /// The user cancelled the question.
    Cancelled,
}

impl BotAuditResult {
    /// The name as the C# enum prints it.
    pub fn name(self) -> &'static str {
        match self {
            BotAuditResult::Allowed => "Allowed",
            BotAuditResult::Denied => "Denied",
            BotAuditResult::Throttled => "Throttled",
            BotAuditResult::LockedOut => "LockedOut",
            BotAuditResult::Executed => "Executed",
            BotAuditResult::Failed => "Failed",
            BotAuditResult::Cancelled => "Cancelled",
        }
    }
}

impl fmt::Display for BotAuditResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One entry (port of `BotAuditEntry`). `detail` is local only: the exact reason of a refusal, the outcome of an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotAuditEntry {
    /// When.
    pub time: UtcTime,
    /// How it ended.
    pub result: BotAuditResult,
    /// Who.
    pub user_id: u64,
    /// The display name, only for information.
    pub user_name: String,
    /// The server.
    pub guild_id: u64,
    /// The channel.
    pub channel_id: u64,
    /// What was asked, `None` when unknown.
    pub command: Option<BotCommand>,
    /// `instance=0 minutes=30 step=Confirm reason=…`.
    pub parameters: String,
    /// The outcome.
    pub detail: String,
}

/// Called for every entry written (`EntryWritten`).
pub type AuditListener = Arc<dyn Fn(&BotAuditEntry) + Send + Sync>;

/// The audit log (port of `BotAuditLog`).
pub struct BotAuditLog {
    directory: PathBuf,
    memory_entries: usize,
    recent: Mutex<VecDeque<BotAuditEntry>>,
    listeners: Mutex<Vec<(u64, AuditListener)>>,
    next_listener: AtomicU64,
}

impl BotAuditLog {
    /// A log in `directory` that keeps the last `memory_entries` entries in memory (200 in the original).
    pub fn new(directory: impl Into<PathBuf>, memory_entries: usize) -> Self {
        Self {
            directory: directory.into(),
            memory_entries,
            recent: Mutex::new(VecDeque::new()),
            listeners: Mutex::new(Vec::new()),
            next_listener: AtomicU64::new(1),
        }
    }

    /// The folder of the files.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The last entries, oldest first (`Recent`).
    pub fn recent(&self) -> Vec<BotAuditEntry> {
        self.recent.lock().map(|r| r.iter().cloned().collect()).unwrap_or_default()
    }

    /// `discord-bot-audit-<yyyyMM>.log` (`GetFileName`).
    pub fn file_name(time: UtcTime) -> String {
        format!("discord-bot-audit-{}.log", time.format("%Y%m"))
    }

    /// Listens to every entry; returns the ID to stop listening.
    pub fn add_listener(&self, listener: AuditListener) -> u64 {
        let id = self.next_listener.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push((id, listener));
        }
        id
    }

    /// Stops a listener.
    pub fn remove_listener(&self, id: u64) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.retain(|(i, _)| *i != id);
        }
    }

    /// Writes an entry (`Write`). Never fails: a full disk must not stop the bot, and the entry stays in memory.
    pub fn write(&self, entry: BotAuditEntry) {
        let clean = BotAuditEntry {
            user_name: field(&entry.user_name),
            parameters: field(&redactor::redact(Some(&entry.parameters))),
            detail: field(&redactor::redact(Some(&entry.detail))),
            ..entry
        };
        if let Ok(mut recent) = self.recent.lock() {
            recent.push_back(clean.clone());
            while recent.len() > self.memory_entries {
                recent.pop_front();
            }
            // Kept in memory, shown in the panel, when the file can not be written.
            let _ = self.append(&clean);
        }
        let listeners: Vec<AuditListener> =
            self.listeners.lock().map(|l| l.iter().map(|(_, f)| f.clone()).collect()).unwrap_or_default();
        for listener in listeners {
            listener(&clean);
        }
    }

    fn append(&self, entry: &BotAuditEntry) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let path = self.directory.join(Self::file_name(entry.time));
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        let mut line = String::new();
        // File.AppendAllText with UTF-8 writes the byte order mark into a new file.
        if file.metadata()?.len() == 0 {
            line.push('\u{FEFF}');
        }
        line.push_str(&Self::format(entry));
        line.push_str(if cfg!(windows) { "\r\n" } else { "\n" });
        file.write_all(line.as_bytes())
    }

    /// One line of the file (`Format`).
    pub fn format(entry: &BotAuditEntry) -> String {
        [
            entry.time.format("%Y-%m-%d %H:%M:%SZ").to_string(),
            entry.result.name().to_uppercase(),
            format!("user={} ({})", entry.user_id, entry.user_name),
            format!("guild={} channel={}", entry.guild_id, entry.channel_id),
            entry.command.map_or_else(|| "-".to_string(), |c| c.name().to_string()),
            entry.parameters.clone(),
            entry.detail.clone(),
        ]
        .join(" | ")
    }
}

/// One line, and no "|": the display name comes from Discord and could otherwise fake the fields that follow it.
fn field(text: &str) -> String {
    sanitize_for_log(Some(text)).replace('|', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::tests::*;
    use crate::token::tests::sample_token;
    use chrono::{TimeDelta, TimeZone, Utc};
    use std::sync::atomic::AtomicUsize;

    fn entry(
        time: UtcTime,
        result: BotAuditResult,
        user: u64,
        name: &str,
        command: Option<BotCommand>,
        parameters: &str,
        detail: &str,
    ) -> BotAuditEntry {
        BotAuditEntry {
            time,
            result,
            user_id: user,
            user_name: name.into(),
            guild_id: GUILD,
            channel_id: CHANNEL,
            command,
            parameters: parameters.into(),
            detail: detail.into(),
        }
    }

    #[test]
    fn one_line_per_entry_and_no_token() {
        let folder = tempfile::tempdir().unwrap();
        let t0 = Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap();
        let token = sample_token();
        let audit = BotAuditLog::new(folder.path().join("audit"), 3);
        let raised = Arc::new(AtomicUsize::new(0));
        let counter = raised.clone();
        audit.add_listener(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        audit.write(entry(
            t0,
            BotAuditResult::Denied,
            STRANGER,
            "Eve\n2026-10-23 12:00:01Z | ALLOWED | user=1",
            Some(BotCommand::Stop),
            &format!("reason=\r\nfake {token}"),
            "MissingRole",
        ));
        let file = folder.path().join("audit").join(BotAuditLog::file_name(t0));
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() == 1 && lines[0].contains("DENIED") && lines[0].contains(&format!("user={STRANGER}")));
        assert!(!lines[0].contains("| ALLOWED |"), "A display name can not fake the fields of an entry");
        assert!(!text.contains(&token) && lines[0].contains(redactor::REPLACEMENT));
        assert_eq!(raised.load(Ordering::Relaxed), 1);
        for i in 0..5 {
            audit.write(entry(
                t0 + TimeDelta::minutes(i),
                BotAuditResult::Allowed,
                OPERATOR,
                "Op",
                Some(BotCommand::Status),
                "",
                "",
            ));
        }
        assert_eq!(audit.recent().len(), 3);
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 6);
        assert_eq!(BotAuditLog::file_name(t0), "discord-bot-audit-202610.log");
        let blocked = folder.path().join("blocked");
        std::fs::write(&blocked, "a file where a folder should be").unwrap();
        let failing = BotAuditLog::new(blocked.join("sub"), 200);
        failing.write(entry(t0, BotAuditResult::Allowed, OPERATOR, "Op", None, "", ""));
        assert_eq!(failing.recent().len(), 1, "An audit log that can not write does not fail");
    }
}
