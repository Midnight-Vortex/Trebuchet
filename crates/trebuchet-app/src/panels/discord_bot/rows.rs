//! The rows of the panel without egui (port of `BotIdListViewModel` and `DiscordBotRows`): the lists of user and role
//! IDs, the lines of the security check and of the audit log, the servers the bot manages, the commands by level, and
//! what the status card shows.

use super::editor::{BotIdInputResult, DiscordBotSettingsEditor};
use super::texts;
use crate::i18n::{Lang, LangExt};
use crate::widgets::Tone;
use trebuchet_discord::audit::{BotAuditEntry, BotAuditResult};
use trebuchet_discord::command::level_of;
use trebuchet_discord::input_rules::sanitize_for_log;
use trebuchet_discord::token::{normalize_token, redactor};
use trebuchet_discord::util::{UtcTime, from_unix};
use trebuchet_discord::{
    BotCheckStatus, BotCommand, BotConfigIssue, BotLevel, DiscordBotProblem, DiscordBotState, DiscordBotStatus,
};

/// Shown where nothing is known.
pub const DASH: &str = "-";

// ---------------------------------------------------------------------------------------------------------------
// ID lists

/// One ID of a list. A locked row (the super admin) can not be removed (`BotIdRow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotIdRow {
    pub id: u64,
    pub locked: bool,
}

/// Which list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdListKind {
    Users,
    Roles,
}

/// Add/remove editor of Discord IDs, allowed users or roles (`BotIdListViewModel`). Every ID is checked by the editor;
/// a pasted token is cleared from the box at once.
#[derive(Debug, Clone)]
pub struct BotIdList {
    pub kind: IdListKind,
    pub input: String,
    error: Option<BotIdInputResult>,
}

impl BotIdList {
    pub fn new(kind: IdListKind) -> Self {
        Self { kind, input: String::new(), error: None }
    }

    /// The rows from the editor. The super admin heads the user list and can not be removed.
    pub fn rows(&self, editor: &DiscordBotSettingsEditor) -> Vec<BotIdRow> {
        match self.kind {
            IdListKind::Users => {
                let admin = editor.super_admin_user_id();
                (admin != 0)
                    .then_some(BotIdRow { id: admin, locked: true })
                    .into_iter()
                    .chain(
                        editor
                            .user_ids()
                            .iter()
                            .filter(|id| **id != admin)
                            .map(|id| BotIdRow { id: *id, locked: false }),
                    )
                    .collect()
            }
            IdListKind::Roles => editor.role_ids().iter().map(|id| BotIdRow { id: *id, locked: false }).collect(),
        }
    }

    pub fn error(&self) -> Option<BotIdInputResult> {
        self.error
    }

    pub fn can_add(&self, enabled: bool) -> bool {
        enabled && !self.input.trim().is_empty()
    }

    /// The box changed: a pasted token goes at once, it is shown in plain text there.
    pub fn input_changed(&mut self) {
        if normalize_token(Some(self.input.trim())).is_some() {
            self.input.clear();
            self.error = Some(BotIdInputResult::LooksLikeToken);
        }
    }

    /// Adds what was typed; true when the editor changed (`Add`).
    pub fn add(&mut self, editor: &mut DiscordBotSettingsEditor, enabled: bool) -> bool {
        // The button is disabled then; this also holds when it is called directly.
        if !enabled {
            return false;
        }
        let result = match self.kind {
            IdListKind::Users => editor.try_add_user(&self.input),
            IdListKind::Roles => editor.try_add_role(&self.input),
        };
        match result {
            BotIdInputResult::Added => {
                self.clear_input();
                true
            }
            BotIdInputResult::LooksLikeToken => {
                self.input.clear();
                self.error = Some(result);
                false
            }
            other => {
                self.error = Some(other);
                false
            }
        }
    }

    /// Removes a row; true when the editor changed (`Remove`).
    pub fn remove(&mut self, editor: &mut DiscordBotSettingsEditor, row: BotIdRow, enabled: bool) -> bool {
        if row.locked || !enabled {
            return false;
        }
        let removed = match self.kind {
            IdListKind::Users => editor.remove_user(row.id),
            IdListKind::Roles => editor.remove_role(row.id),
        };
        if removed {
            self.error = None;
        }
        removed
    }

    pub fn clear_input(&mut self) {
        self.input.clear();
        self.error = None;
    }
}

/// The super admin being replaced: the input and why it was refused.
#[derive(Debug, Clone, Default)]
pub struct SuperAdminInput {
    pub editing: bool,
    pub input: String,
    pub error: Option<BotIdInputResult>,
}

impl SuperAdminInput {
    /// `ChangeSuperAdminCommand`.
    pub fn begin(&mut self, can_edit: bool) {
        self.input.clear();
        self.error = None;
        self.editing = can_edit;
    }

    /// `CancelSuperAdminCommand`.
    pub fn cancel(&mut self) {
        self.input.clear();
        self.error = None;
        self.editing = false;
    }

    /// The box changed: a pasted token goes at once.
    pub fn input_changed(&mut self) {
        if normalize_token(Some(self.input.trim())).is_some() {
            self.input.clear();
            self.error = Some(BotIdInputResult::LooksLikeToken);
        }
    }

    /// Checks the input (`ApplySuperAdminCommand`): the new ID to confirm, or `None` when there is nothing to do or it
    /// was refused (then the error says why).
    pub fn check(&mut self, editor: &DiscordBotSettingsEditor) -> Option<u64> {
        match editor.check_super_admin(&self.input) {
            Ok(id) => Some(id),
            Err(BotIdInputResult::Duplicate) => {
                self.cancel();
                None
            }
            Err(result) => {
                // A pasted token is shown in plain text in the box: out at once.
                if result == BotIdInputResult::LooksLikeToken {
                    self.input.clear();
                }
                self.error = Some(result);
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Servers and commands

/// Instance rows follow the number of server instances of Trebuchet (`ShowInstances`).
pub fn instance_rows(instance_count: usize) -> std::ops::Range<i32> {
    0..instance_count.min(trebuchet_discord::input_rules::MAX_INSTANCE as usize + 1) as i32
}

/// A row of the list of servers writes into the editor; true when it changed (`BotInstanceRow.IsManaged`).
pub fn set_managed(
    editor: &mut DiscordBotSettingsEditor,
    instance: i32,
    managed: bool,
    instance_count: usize,
    can_edit: bool,
) -> bool {
    if !can_edit || managed == editor.is_instance_managed(instance) {
        return false;
    }
    editor.set_instance_managed(instance, managed, instance_count);
    true
}

/// The commands of one level with the note what the level means (`BotCommandGroup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCommandGroup {
    pub level: BotLevel,
    pub commands: Vec<BotCommand>,
}

impl BotCommandGroup {
    /// Critical and super admin commands: marked with a warning.
    pub fn is_restricted(&self) -> bool {
        self.level >= BotLevel::Critical
    }
}

/// The super admin always may use every command, so the commands of that level have no switch: its note says so.
pub fn command_groups() -> Vec<BotCommandGroup> {
    [BotLevel::Read, BotLevel::Manage, BotLevel::Critical, BotLevel::SuperAdmin]
        .into_iter()
        .map(|level| BotCommandGroup {
            level,
            commands: BotCommand::ALL
                .into_iter()
                .filter(|c| level_of(*c) == level && level != BotLevel::SuperAdmin)
                .collect(),
        })
        .filter(|g| !g.commands.is_empty() || g.level == BotLevel::SuperAdmin)
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Check and audit lines

/// The traffic light of a check line (`SecurityCheckRow`).
pub fn check_tone(status: BotCheckStatus) -> Tone {
    match status {
        BotCheckStatus::Ok => Tone::Success,
        BotCheckStatus::Warning => Tone::Warning,
        BotCheckStatus::Error => Tone::Danger,
    }
}

pub fn check_icon(status: BotCheckStatus) -> &'static str {
    use egui_phosphor::regular as icon;
    match status {
        BotCheckStatus::Ok => icon::CHECK_CIRCLE,
        BotCheckStatus::Warning => icon::WARNING,
        BotCheckStatus::Error => icon::X_CIRCLE,
    }
}

/// A line of the audit log (`AuditEntryRow`). The texts are cleaned and without tokens already; cleaned again to be
/// sure.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    pub time: String,
    pub result: &'static str,
    pub tone: Tone,
    pub text: String,
}

impl AuditRow {
    pub fn new(l: Lang, entry: &BotAuditEntry, offset_seconds: i64) -> Self {
        let name = clean(&entry.user_name);
        let mut parts =
            vec![if name.is_empty() { entry.user_id.to_string() } else { format!("{} ({name})", entry.user_id) }];
        parts.push(entry.command.map_or(DASH, |c| texts::command(l, c)).to_owned());
        parts.extend([clean(&entry.parameters), clean(&entry.detail)].into_iter().filter(|p| !p.is_empty()));
        Self {
            time: local_text(entry.time, offset_seconds, "%Y-%m-%d %H:%M:%S"),
            result: texts::audit_result(l, entry.result),
            tone: audit_tone(entry.result),
            text: parts.join("  ·  "),
        }
    }
}

pub fn audit_tone(result: BotAuditResult) -> Tone {
    match result {
        BotAuditResult::Allowed | BotAuditResult::Executed => Tone::Success,
        BotAuditResult::Throttled | BotAuditResult::Cancelled => Tone::Warning,
        _ => Tone::Danger,
    }
}

fn clean(text: &str) -> String {
    sanitize_for_log(Some(&redactor::redact_str(text)))
}

// ---------------------------------------------------------------------------------------------------------------
// Status

/// What the status card shows (`RefreshStatus`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusView {
    pub state: DiscordBotState,
    pub problem: DiscordBotProblem,
    /// The problems of the settings, only while that is the problem.
    pub issues: Vec<BotConfigIssue>,
    pub bot_name: String,
    pub guild_name: String,
    pub latency_ms: Option<i32>,
    pub connected_since: Option<UtcTime>,
    pub can_start: bool,
    pub can_stop: bool,
    pub can_reconnect: bool,
}

impl StatusView {
    /// `status`: the bot, `None` when there is none; `available`: start, stop and check are possible.
    pub fn new(status: Option<&DiscordBotStatus>, available: bool) -> Self {
        let state = status.map_or(DiscordBotState::Stopped, |s| s.state);
        let problem = status.map_or(DiscordBotProblem::None, |s| s.problem);
        let connected = state == DiscordBotState::Connected;
        let available = available && status.is_some();
        Self {
            state,
            problem,
            issues: match status {
                Some(s) if problem == DiscordBotProblem::InvalidSettings => s.issues.clone(),
                _ => Vec::new(),
            },
            bot_name: display(status.and_then(|s| s.bot_name.as_deref())),
            guild_name: display(status.and_then(|s| s.guild_name.as_deref())),
            latency_ms: status.map(|s| s.latency_ms).filter(|ms| connected && *ms >= 0),
            connected_since: status.and_then(|s| s.connected_since).filter(|_| connected),
            can_start: available && matches!(state, DiscordBotState::Stopped | DiscordBotState::Error),
            can_stop: available
                && matches!(state, DiscordBotState::Starting | DiscordBotState::Connected | DiscordBotState::Error),
            can_reconnect: available && matches!(state, DiscordBotState::Connected | DiscordBotState::Error),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.state == DiscordBotState::Connected
    }

    /// Connecting or stopping.
    pub fn is_transitioning(&self) -> bool {
        matches!(self.state, DiscordBotState::Starting | DiscordBotState::Stopping)
    }

    pub fn is_failed(&self) -> bool {
        self.state == DiscordBotState::Error || self.problem != DiscordBotProblem::None
    }

    /// The color of the state.
    pub fn tone(&self) -> Tone {
        if self.is_failed() {
            Tone::Danger
        } else if self.is_connected() {
            Tone::Success
        } else if self.is_transitioning() {
            Tone::Warning
        } else {
            Tone::Neutral
        }
    }
}

/// Names come from Discord: one clean line (`Display`).
fn display(text: Option<&str>) -> String {
    let clean = sanitize_for_log(text);
    if clean.is_empty() { DASH.to_owned() } else { clean }
}

// ---------------------------------------------------------------------------------------------------------------
// Times

/// The local time zone now, in seconds east of UTC.
pub fn local_offset_seconds() -> i64 {
    i64::from(trebuchet_support::dates::now_local().offset().local_minus_utc())
}

/// Unix seconds now.
pub fn now_seconds() -> i64 {
    trebuchet_support::dates::now_local().timestamp()
}

/// A UTC time as local time with a `strftime` pattern.
pub fn local_text(time: UtcTime, offset_seconds: i64, pattern: &str) -> String {
    let local = from_unix((time.timestamp() + offset_seconds).max(0) as u64);
    local.format(pattern).to_string()
}

/// "30.11.2026 14:05 (3 Stunden, 12 Minuten)" (`FormatSince`: local time and how long it runs).
pub fn format_since(l: Lang, since: UtcTime, now_seconds: i64, offset_seconds: i64) -> String {
    let pattern = match l {
        Lang::De => "%d.%m.%Y %H:%M",
        Lang::Fr => "%d/%m/%Y %H:%M",
        Lang::En => "%Y-%m-%d %H:%M",
    };
    let local = local_text(since, offset_seconds, pattern);
    let running = now_seconds - since.timestamp();
    if running > 0 { format!("{local} ({})", humanize(l, running)) } else { local }
}

/// The two largest units of a duration: "3 hours, 12 minutes" (`TimeSpan.Humanize(2)`).
pub fn humanize(l: Lang, seconds: i64) -> String {
    // Seconds of the unit; German one and many, English one and many.
    let units: [(i64, [&str; 4]); 4] = [
        (86_400, ["Tag", "Tage", "day", "days"]),
        (3_600, ["Stunde", "Stunden", "hour", "hours"]),
        (60, ["Minute", "Minuten", "minute", "minutes"]),
        (1, ["Sekunde", "Sekunden", "second", "seconds"]),
    ];
    let mut rest = seconds.max(0);
    let mut parts = Vec::new();
    for (size, [de_one, de_many, en_one, en_many]) in units {
        let count = rest / size;
        rest %= size;
        if count > 0 && parts.len() < 2 {
            let (one, many) = (l.t(de_one, en_one), l.t(de_many, en_many));
            parts.push(format!("{count} {}", if count == 1 { one } else { many }));
        }
    }
    if parts.is_empty() {
        return format!("0 {}", l.t("Sekunden", "seconds"));
    }
    parts.join(", ")
}

/// A sample time some seconds before now (sample data).
pub fn seconds_ago(seconds: i64) -> UtcTime {
    from_unix((now_seconds() - seconds).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::discord_bot::editor::tests::{ADMIN, CHANNEL, GUILD, USER, sample_token, valid_config};
    use std::path::Path;

    #[test]
    fn id_lists_check_every_id() {
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&valid_config(Path::new("")));
        let mut users = BotIdList::new(IdListKind::Users);
        let rows = users.rows(&editor);
        assert!(rows.len() == 2 && rows[0].locked && rows[0].id == ADMIN, "The super admin heads the list, locked");

        users.input = "1234".into();
        assert!(!users.add(&mut editor, true));
        assert!(users.error().is_some() && users.rows(&editor).len() == 2 && users.input == "1234", "Refused");
        users.input = sample_token();
        assert!(!users.add(&mut editor, true));
        assert!(users.error() == Some(BotIdInputResult::LooksLikeToken) && users.input.is_empty(), "Cleared at once");
        users.input = sample_token();
        users.input_changed();
        assert!(users.input.is_empty(), "A pasted token goes from the box before anything is clicked");
        users.input = "200000000000000009".into();
        assert!(users.add(&mut editor, true));
        assert!(users.error().is_none() && users.rows(&editor).len() == 3 && users.input.is_empty(), "Added");

        let locked = users.rows(&editor)[0];
        assert!(!users.remove(&mut editor, locked, true) && editor.super_admin_user_id() == ADMIN, "Locked");
        let last = users.rows(&editor)[2];
        assert!(users.remove(&mut editor, last, true) && users.rows(&editor).len() == 2, "Another row can be removed");

        users.input = "200000000000000008".into();
        assert!(!users.can_add(false), "A list that can not be edited can not add");
        assert!(!users.add(&mut editor, false));
        let row = users.rows(&editor)[1];
        assert!(!users.remove(&mut editor, row, false));
        assert!(
            editor.user_ids().contains(&USER) && !editor.user_ids().contains(&200_000_000_000_000_008),
            "A list that can not be edited changes nothing, even when it is called directly"
        );

        let mut roles = BotIdList::new(IdListKind::Roles);
        roles.input = GUILD.to_string();
        assert!(!roles.add(&mut editor, true) && roles.error() == Some(BotIdInputResult::EveryoneRole));
    }

    #[test]
    fn the_super_admin_is_replaced_only_after_a_check() {
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&valid_config(Path::new("")));
        let mut input = SuperAdminInput::default();
        input.begin(false);
        assert!(!input.editing, "Settings that can not be edited can not change the super admin");
        input.begin(true);
        input.input = ADMIN.to_string();
        assert!(input.check(&editor).is_none() && !input.editing, "The same super admin is no change");
        input.begin(true);
        input.input = "12".into();
        assert!(input.check(&editor).is_none() && input.error == Some(BotIdInputResult::Invalid) && input.editing);
        input.input = sample_token();
        assert!(input.check(&editor).is_none() && input.input.is_empty(), "A pasted token goes at once");
        input.input = USER.to_string();
        assert_eq!(input.check(&editor), Some(USER));
        assert_eq!(editor.super_admin_user_id(), ADMIN, "Not set before the confirmation");
    }

    #[test]
    fn server_rows_and_command_groups() {
        let mut editor = DiscordBotSettingsEditor::new();
        editor.load(&valid_config(Path::new("")));
        assert!(set_managed(&mut editor, 1, false, 3, true) && !editor.is_instance_managed(1), "A row edits");
        assert!(!set_managed(&mut editor, 1, false, 3, true), "No change, no edit");
        assert!(
            !set_managed(&mut editor, 0, false, 3, false) && editor.is_instance_managed(0),
            "Locked rows do nothing"
        );
        assert_eq!(instance_rows(3), 0..3);
        assert_eq!(instance_rows(500), 0..100);

        let groups = command_groups();
        assert_eq!(
            groups.iter().map(|g| g.level).collect::<Vec<_>>(),
            [BotLevel::Read, BotLevel::Manage, BotLevel::Critical, BotLevel::SuperAdmin]
        );
        assert!(groups[3].commands.is_empty() && groups[3].is_restricted() && !groups[1].is_restricted());
        assert_eq!(groups[2].commands, [BotCommand::RestartNow, BotCommand::Stop]);
        assert_eq!(groups.iter().map(|g| g.commands.len()).sum::<usize>(), 7, "Super admin commands have no switch");
    }

    #[test]
    fn audit_lines_never_show_a_token() {
        let token = sample_token();
        let entry = BotAuditEntry {
            time: from_unix(1_790_000_000),
            result: BotAuditResult::Denied,
            user_id: USER,
            user_name: format!("name\nfake line {token}"),
            guild_id: GUILD,
            channel_id: CHANNEL,
            command: Some(BotCommand::Stop),
            parameters: format!("p={token}"),
            detail: format!("detail {token}"),
        };
        let row = AuditRow::new(Lang::En, &entry, 0);
        assert!(!row.text.contains(&token) && !row.text.contains('\n') && row.text.contains(&USER.to_string()));
        assert!(row.tone == Tone::Danger && row.result == Lang::En.tr("DiscordBotAuditResultDenied"));
        assert!(row.text.contains(texts::command(Lang::En, BotCommand::Stop)));
        assert_eq!(row.time, "2026-09-21 14:13:20");
        assert_eq!(AuditRow::new(Lang::En, &entry, 3600).time, "2026-09-21 15:13:20", "Shown in local time");
        assert_eq!(audit_tone(BotAuditResult::Executed), Tone::Success);
        assert_eq!(audit_tone(BotAuditResult::Cancelled), Tone::Warning);
        assert_eq!(check_tone(BotCheckStatus::Warning), Tone::Warning);
        assert_eq!(check_icon(BotCheckStatus::Ok), egui_phosphor::regular::CHECK_CIRCLE);
    }

    #[test]
    fn the_status_card_follows_the_bot() {
        let none = StatusView::new(None, true);
        assert!(none.state == DiscordBotState::Stopped && !none.can_start && none.bot_name == DASH, "No bot: no start");
        let stopped = DiscordBotStatus { latency_ms: -1, ..Default::default() };
        let view = StatusView::new(Some(&stopped), true);
        assert!(view.can_start && !view.can_stop && !view.can_reconnect && view.tone() == Tone::Neutral);
        assert!(!StatusView::new(Some(&stopped), false).can_start, "Not available: nothing can be started");

        let connected = DiscordBotStatus {
            state: DiscordBotState::Connected,
            bot_name: Some("Bot\nfake".into()),
            guild_name: Some("Exiled".into()),
            latency_ms: 42,
            connected_since: Some(from_unix(1_000)),
            ..Default::default()
        };
        let view = StatusView::new(Some(&connected), true);
        assert!(!view.can_start && view.can_stop && view.can_reconnect && view.tone() == Tone::Success);
        assert!(!view.bot_name.contains('\n') && view.guild_name == "Exiled" && view.latency_ms == Some(42));
        assert!(view.connected_since.is_some());

        let invalid = DiscordBotStatus {
            state: DiscordBotState::Error,
            problem: DiscordBotProblem::InvalidSettings,
            issues: vec![BotConfigIssue {
                kind: trebuchet_discord::BotConfigIssueKind::NoRoles,
                detail: String::new(),
            }],
            latency_ms: 42,
            ..Default::default()
        };
        let view = StatusView::new(Some(&invalid), true);
        assert!(view.is_failed() && view.issues.len() == 1 && view.latency_ms.is_none() && view.can_start);
        assert!(view.can_stop && view.can_reconnect && view.tone() == Tone::Danger);
        let starting = DiscordBotStatus { state: DiscordBotState::Starting, ..Default::default() };
        let view = StatusView::new(Some(&starting), true);
        assert!(view.is_transitioning() && view.can_stop && !view.can_start && view.tone() == Tone::Warning);
    }

    #[test]
    fn times_are_local_and_readable() {
        let since = from_unix(1_790_000_000);
        assert_eq!(
            format_since(Lang::De, since, 1_790_000_000 + 3 * 3600 + 12 * 60 + 5, 3600),
            "21.09.2026 15:13 (3 Stunden, 12 Minuten)"
        );
        assert_eq!(format_since(Lang::En, since, 1_790_000_000 + 61, 0), "2026-09-21 14:13 (1 minute, 1 second)");
        assert_eq!(format_since(Lang::En, since, 1_790_000_000, 0), "2026-09-21 14:13");
        assert_eq!(humanize(Lang::En, 2 * 86_400 + 5), "2 days, 5 seconds");
        assert_eq!(humanize(Lang::De, 0), "0 Sekunden");
    }
}
