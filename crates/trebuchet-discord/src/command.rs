//! Discord IDs and the fixed list of commands with their levels (port of `BotId.cs` and `BotCommand.cs`).

use std::fmt;

/// Discord IDs (snowflakes) of users, roles, channels and servers (port of `BotId`).
pub mod bot_id {
    /// Real IDs have 17 to 20 digits. 0 and small numbers are typos, never an ID.
    pub const MIN_VALUE: u64 = 10_000_000_000_000_000;

    /// An ID of 17 to 20 digits (`BotId.IsValid`).
    pub fn is_valid(id: u64) -> bool {
        id >= MIN_VALUE
    }

    /// Accepts digits only: no sign, spaces, separators or text around the number (`BotId.TryParse`).
    pub fn try_parse(text: Option<&str>) -> Option<u64> {
        let text = text?;
        if !(17..=20).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse::<u64>().ok().filter(|id| is_valid(*id))
    }
}

/// Everything the bot can do (port of the enum `BotCommand`). There is deliberately nothing free-form: no RCon, no
/// scripts, no files, no mods, no settings, no permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BotCommand {
    /// Show the state of the servers.
    Status,
    /// Postpone the pending restart, stop or update by some minutes.
    Postpone,
    /// End a postponement: the automatic restarts run again.
    Resume,
    /// Cancel the restart or stop that is counting down.
    Cancel,
    /// Restart a running server now (with the warnings of its save).
    RestartNow,
    /// Stop a running server.
    Stop,
    /// Start a stopped server.
    Start,
    /// Check for updates and install them.
    Update,
    /// Ask Steam whether mods or the server need an update. Installs nothing.
    CheckUpdates,
    /// Make the channel of the command the only channel the bot listens to.
    SetChannel,
}

impl BotCommand {
    /// Every command in the order of the C# enum (`Enum.GetValues<BotCommand>()`).
    pub const ALL: [BotCommand; 10] = [
        BotCommand::Status,
        BotCommand::Postpone,
        BotCommand::Resume,
        BotCommand::Cancel,
        BotCommand::RestartNow,
        BotCommand::Stop,
        BotCommand::Start,
        BotCommand::Update,
        BotCommand::CheckUpdates,
        BotCommand::SetChannel,
    ];

    /// The name as the settings file stores it (`BotCommand.ToString()`).
    pub fn name(self) -> &'static str {
        match self {
            BotCommand::Status => "Status",
            BotCommand::Postpone => "Postpone",
            BotCommand::Resume => "Resume",
            BotCommand::Cancel => "Cancel",
            BotCommand::RestartNow => "RestartNow",
            BotCommand::Stop => "Stop",
            BotCommand::Start => "Start",
            BotCommand::Update => "Update",
            BotCommand::CheckUpdates => "CheckUpdates",
            BotCommand::SetChannel => "SetChannel",
        }
    }

    /// The command of an exact name (case sensitive, no numbers), as the settings check needs it.
    pub fn from_name(name: &str) -> Option<BotCommand> {
        BotCommand::ALL.into_iter().find(|c| c.name() == name)
    }
}

impl fmt::Display for BotCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Who may use a command (port of `BotLevel`). Each level includes the ones above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BotLevel {
    /// Every authorized user.
    Read = 0,
    /// Every authorized user.
    Manage = 1,
    /// Every authorized user whose command is switched on (the super admin always), with a confirmation.
    Critical = 2,
    /// Only the super admin, always, with a confirmation.
    SuperAdmin = 3,
}

/// How long the automatic restarts wait after somebody cancelled a countdown that the schedule or an update started on its
/// own (`BotCommands.CancelHoldMinutes`). It counts against the postponement chain of the server.
pub const CANCEL_HOLD_MINUTES: i32 = 30;

/// The level of a command, fixed in code (`BotCommands.LevelOf`).
pub fn level_of(command: BotCommand) -> BotLevel {
    match command {
        BotCommand::Status => BotLevel::Read,
        BotCommand::Postpone | BotCommand::Resume | BotCommand::Cancel | BotCommand::CheckUpdates => BotLevel::Manage,
        BotCommand::RestartNow | BotCommand::Stop => BotLevel::Critical,
        BotCommand::Start | BotCommand::Update | BotCommand::SetChannel => BotLevel::SuperAdmin,
    }
}

/// Critical and super admin commands run only after the confirmation button (`BotCommands.NeedsConfirmation`).
pub fn needs_confirmation(command: BotCommand) -> bool {
    level_of(command) >= BotLevel::Critical
}

/// Counts against the limit of critical actions (`BotCommands.IsLimited`).
pub fn is_limited(command: BotCommand) -> bool {
    matches!(command, BotCommand::RestartNow | BotCommand::Stop | BotCommand::Start | BotCommand::Update)
}

/// Commands that are on in a new settings file (`BotCommands.EnabledByDefault`).
pub const ENABLED_BY_DEFAULT: [BotCommand; 6] = [
    BotCommand::Status,
    BotCommand::Postpone,
    BotCommand::Resume,
    BotCommand::Cancel,
    BotCommand::CheckUpdates,
    BotCommand::SetChannel,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_17_to_20_digits() {
        assert_eq!(bot_id::try_parse(Some("12345678901234567")), Some(12_345_678_901_234_567));
        assert!(bot_id::try_parse(Some("18446744073709551615")).is_some());
        for bad in [
            None,
            Some(""),
            Some("0"),
            Some("1234"),
            Some("1234567890123456"),
            Some(" 12345678901234567"),
            Some("+12345678901234567"),
            Some("12345678901234567 "),
            Some("1234567890123456a"),
            Some("184467440737095516150"),
            Some("-12345678901234567"),
            Some("１２３４５６７８９０１２３４５６７"),
        ] {
            assert!(bot_id::try_parse(bad).is_none(), "{bad:?} is no ID");
        }
    }

    #[test]
    fn levels_and_confirmations() {
        assert!(BotCommand::ALL.iter().all(|c| needs_confirmation(*c) == (level_of(*c) >= BotLevel::Critical)));
        assert!(!needs_confirmation(BotCommand::Postpone) && !needs_confirmation(BotCommand::Status));
        assert!(
            ENABLED_BY_DEFAULT.contains(&BotCommand::CheckUpdates)
                && level_of(BotCommand::CheckUpdates) == BotLevel::Manage
        );
        assert!(!needs_confirmation(BotCommand::CheckUpdates) && !is_limited(BotCommand::CheckUpdates));
        assert!(ENABLED_BY_DEFAULT.contains(&BotCommand::Cancel) && level_of(BotCommand::Cancel) == BotLevel::Manage);
        assert!(!needs_confirmation(BotCommand::Cancel) && !is_limited(BotCommand::Cancel));
        assert_eq!(BotCommand::from_name("RestartNow"), Some(BotCommand::RestartNow));
        assert_eq!(BotCommand::from_name("status"), None);
    }
}
