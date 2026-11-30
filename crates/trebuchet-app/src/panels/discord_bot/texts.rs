//! The texts of the panel for the states, problems, issues and checks of the bot (port of `DiscordBotTexts`) and of the
//! setup help (port of `DiscordBotHelp`): the resources of the original in every UI language.

use super::editor::BotIdInputResult;
use crate::i18n::Lang;
use trebuchet_discord::audit::BotAuditResult;
use trebuchet_discord::input_rules::sanitize_for_log;
use trebuchet_discord::token::redactor;
use trebuchet_discord::{
    BotCheckItem, BotCheckKind, BotCheckStatus, BotCommand, BotConfigIssue, BotConfigIssueKind, BotLevel,
    DiscordBotProblem, DiscordBotState,
};

/// The page the "open the guide" button of the setup help opens (`DiscordBotPanel.SetupGuideUrl`).
pub const SETUP_GUIDE_URL: &str = "https://github.com/Midnight-Vortex/Trebuchet/blob/master/docs/INSTALLME.md";

/// The state of the bot (`State`).
pub fn state(l: Lang, state: DiscordBotState) -> &'static str {
    l.tr(match state {
        DiscordBotState::Stopped => "DiscordBotStateStopped",
        DiscordBotState::Starting => "DiscordBotStateStarting",
        DiscordBotState::Connected => "DiscordBotStateConnected",
        DiscordBotState::Stopping => "DiscordBotStateStopping",
        DiscordBotState::Error => "DiscordBotStateError",
    })
}

/// A readable reason; empty for [`DiscordBotProblem::None`] (`Problem`).
pub fn problem(l: Lang, problem: DiscordBotProblem) -> &'static str {
    let key = match problem {
        DiscordBotProblem::None => return "",
        DiscordBotProblem::NoToken => "DiscordBotProblemNoToken",
        DiscordBotProblem::InvalidSettings => "DiscordBotProblemInvalidSettings",
        DiscordBotProblem::TokenInUse => "DiscordBotProblemTokenInUse",
        DiscordBotProblem::LoginFailed => "DiscordBotProblemLoginFailed",
        DiscordBotProblem::GuildNotFound => "DiscordBotProblemGuildNotFound",
        DiscordBotProblem::ConnectionLost => "DiscordBotProblemConnectionLost",
        DiscordBotProblem::CommandsNotRegistered => "DiscordBotProblemCommandsNotRegistered",
        DiscordBotProblem::Unknown => "DiscordBotProblemUnknown",
    };
    l.tr(key)
}

/// What is wrong with the settings, with the field it is about. Never repeats a secret (`Issue`).
pub fn issue(l: Lang, issue: &BotConfigIssue) -> String {
    let text = l.tr(match issue.kind {
        BotConfigIssueKind::GuildMissing => "DiscordBotIssueGuildMissing",
        BotConfigIssueKind::SuperAdminMissing => "DiscordBotIssueSuperAdminMissing",
        BotConfigIssueKind::InvalidId => "DiscordBotIssueInvalidId",
        BotConfigIssueKind::NoRoles => "DiscordBotIssueNoRoles",
        BotConfigIssueKind::EveryoneRole => "DiscordBotIssueEveryoneRole",
        BotConfigIssueKind::InvalidLimit => "DiscordBotIssueInvalidLimit",
        BotConfigIssueKind::InvalidPostponeChoices => "DiscordBotIssueInvalidPostponeChoices",
        BotConfigIssueKind::UnknownCommand => "DiscordBotIssueUnknownCommand",
        BotConfigIssueKind::InvalidUrl => "DiscordBotIssueInvalidUrl",
        BotConfigIssueKind::InvalidName => "DiscordBotIssueInvalidName",
        BotConfigIssueKind::BotNameLength => "DiscordBotIssueBotNameLength",
    });
    // The list of choices is shown in its own field; repeating it adds nothing.
    if issue.kind == BotConfigIssueKind::InvalidPostponeChoices || issue.detail.trim().is_empty() {
        return text.to_owned();
    }
    format!("{text}: {}", localize_detail(l, &redactor::redact_str(&issue.detail)))
}

/// "CooldownSeconds: 0 (1-300)" becomes "Wait between two commands (seconds): 0 (1-300)" (`LocalizeDetail`).
pub fn localize_detail(l: Lang, detail: &str) -> String {
    let colon = detail.find(':');
    let field = colon.map_or(detail, |c| &detail[..c]).trim();
    match (field_label(l, field), colon) {
        (None, _) => detail.to_owned(),
        (Some(label), None) => label.to_owned(),
        (Some(label), Some(c)) => format!("{label}{}", &detail[c..]),
    }
}

/// The label the panel shows for a setting; `None` for an unknown name (`FieldLabel`).
pub fn field_label(l: Lang, field: &str) -> Option<&'static str> {
    let key = match field {
        "GuildId" => "DiscordBotGuild",
        "SuperAdminUserId" => "DiscordBotSuperAdmin",
        "AllowedUserIds" => "DiscordBotUsers",
        "AllowedRoleIds" => "DiscordBotRoles",
        "AllowedChannelIds" => "DiscordBotAdminChannel",
        "AuditChannelId" => "DiscordBotAuditChannel",
        "AuditName" => "DiscordBotAuditName",
        "AuditAvatarUrl" => "DiscordBotAuditAvatar",
        "CommunityName" => "DiscordBotCommunityName",
        "CommunityAvatarUrl" => "DiscordBotCommunityAvatar",
        "CommunityLeadMinutes" => "DiscordBotCommunityLead",
        "ModUpdatesName" => "DiscordBotModUpdatesName",
        "ModUpdatesAvatarUrl" => "DiscordBotModUpdatesAvatar",
        "CooldownSeconds" => "DiscordBotCooldown",
        "CriticalLimit" => "DiscordBotCriticalLimit",
        "CriticalWindowMinutes" => "DiscordBotCriticalWindow",
        "LockoutAttempts" => "DiscordBotLockoutAttempts",
        "LockoutMinutes" => "DiscordBotLockoutMinutes",
        "MaxPauseMinutes" => "DiscordBotMaxPause",
        "ActionDelayMinutes" => "DiscordBotActionDelay",
        "PostponeChoices" => "DiscordBotPostponeChoices",
        _ => return None,
    };
    Some(l.tr(key))
}

/// Why an ID typed into the panel was not taken; empty for [`BotIdInputResult::Added`] (`IdInput`).
pub fn id_input(l: Lang, result: BotIdInputResult) -> &'static str {
    let key = match result {
        BotIdInputResult::Added => return "",
        BotIdInputResult::Invalid => "DiscordBotIdInvalid",
        BotIdInputResult::Duplicate => "DiscordBotIdDuplicate",
        BotIdInputResult::EveryoneRole => "DiscordBotIdEveryone",
        BotIdInputResult::LooksLikeToken => "DiscordBotIdLooksLikeToken",
    };
    l.tr(key)
}

/// The text of one result of the security check (`Check`).
pub fn check(l: Lang, kind: BotCheckKind, status: BotCheckStatus) -> &'static str {
    use BotCheckKind as K;
    use BotCheckStatus as S;
    l.tr(match (kind, status) {
        (K::Token, S::Ok) => "DiscordBotCheckTokenOk",
        (K::Token, S::Warning) => "DiscordBotCheckTokenWarning",
        (K::Token, S::Error) => "DiscordBotCheckTokenError",
        (K::Settings, S::Ok) => "DiscordBotCheckSettingsOk",
        (K::Settings, S::Warning) => "DiscordBotCheckSettingsWarning",
        (K::Settings, S::Error) => "DiscordBotCheckSettingsError",
        (K::Guild, S::Ok) => "DiscordBotCheckGuildOk",
        (K::Guild, S::Warning) => "DiscordBotCheckGuildWarning",
        (K::Guild, S::Error) => "DiscordBotCheckGuildError",
        (K::Roles, S::Ok) => "DiscordBotCheckRolesOk",
        (K::Roles, S::Warning) => "DiscordBotCheckRolesWarning",
        (K::Roles, S::Error) => "DiscordBotCheckRolesError",
        (K::EveryoneRole, S::Ok) => "DiscordBotCheckEveryoneRoleOk",
        (K::EveryoneRole, S::Warning) => "DiscordBotCheckEveryoneRoleWarning",
        (K::EveryoneRole, S::Error) => "DiscordBotCheckEveryoneRoleError",
        (K::OtherGuilds, S::Ok) => "DiscordBotCheckOtherGuildsOk",
        (K::OtherGuilds, S::Warning) => "DiscordBotCheckOtherGuildsWarning",
        (K::OtherGuilds, S::Error) => "DiscordBotCheckOtherGuildsError",
        (K::AdministratorPermission, S::Ok) => "DiscordBotCheckAdministratorPermissionOk",
        (K::AdministratorPermission, S::Warning) => "DiscordBotCheckAdministratorPermissionWarning",
        (K::AdministratorPermission, S::Error) => "DiscordBotCheckAdministratorPermissionError",
        (K::Channel, S::Ok) => "DiscordBotCheckChannelOk",
        (K::Channel, S::Warning) => "DiscordBotCheckChannelWarning",
        (K::Channel, S::Error) => "DiscordBotCheckChannelError",
        (K::Connection, S::Ok) => "DiscordBotCheckConnectionOk",
        (K::Connection, S::Warning) => "DiscordBotCheckConnectionWarning",
        (K::Connection, S::Error) => "DiscordBotCheckConnectionError",
    })
}

/// The line of the check list: the text of the panel, then the short detail of the bot, never a token (`CheckLine`).
pub fn check_line(l: Lang, item: &BotCheckItem) -> String {
    let text = check(l, item.kind, item.status);
    let detail = sanitize_for_log(Some(&redactor::redact_str(&item.detail)));
    if detail.is_empty() { text.to_owned() } else { format!("{text} ({detail})") }
}

/// The name of a command with its slash command (`Command`).
pub fn command(l: Lang, command: BotCommand) -> &'static str {
    l.tr(match command {
        BotCommand::Status => "DiscordBotCommandStatus",
        BotCommand::Postpone => "DiscordBotCommandPostpone",
        BotCommand::Resume => "DiscordBotCommandResume",
        BotCommand::Cancel => "DiscordBotCommandCancel",
        BotCommand::RestartNow => "DiscordBotCommandRestartNow",
        BotCommand::Stop => "DiscordBotCommandStop",
        BotCommand::Start => "DiscordBotCommandStart",
        BotCommand::Update => "DiscordBotCommandUpdate",
        BotCommand::CheckUpdates => "DiscordBotCommandCheckUpdates",
        BotCommand::SetChannel => "DiscordBotCommandSetChannel",
    })
}

/// What a command does (`CommandDescription`).
pub fn command_description(l: Lang, command: BotCommand) -> &'static str {
    l.tr(match command {
        BotCommand::Status => "DiscordBotCommandStatusText",
        BotCommand::Postpone => "DiscordBotCommandPostponeText",
        BotCommand::Resume => "DiscordBotCommandResumeText",
        BotCommand::Cancel => "DiscordBotCommandCancelText",
        BotCommand::RestartNow => "DiscordBotCommandRestartNowText",
        BotCommand::Stop => "DiscordBotCommandStopText",
        BotCommand::Start => "DiscordBotCommandStartText",
        BotCommand::Update => "DiscordBotCommandUpdateText",
        BotCommand::CheckUpdates => "DiscordBotCommandCheckUpdatesText",
        BotCommand::SetChannel => "DiscordBotCommandSetChannelText",
    })
}

/// The name of a level (`Level`).
pub fn level(l: Lang, level: BotLevel) -> &'static str {
    l.tr(match level {
        BotLevel::Read => "DiscordBotLevelRead",
        BotLevel::Manage => "DiscordBotLevelManage",
        BotLevel::Critical => "DiscordBotLevelCritical",
        BotLevel::SuperAdmin => "DiscordBotLevelSuperAdmin",
    })
}

/// Who may use the commands of a level (`LevelDescription`).
pub fn level_description(l: Lang, level: BotLevel) -> &'static str {
    l.tr(match level {
        BotLevel::Read => "DiscordBotLevelReadText",
        BotLevel::Manage => "DiscordBotLevelManageText",
        BotLevel::Critical => "DiscordBotLevelCriticalText",
        BotLevel::SuperAdmin => "DiscordBotLevelSuperAdminText",
    })
}

/// How an entry of the audit log ended (`AuditResult`).
pub fn audit_result(l: Lang, result: BotAuditResult) -> &'static str {
    l.tr(match result {
        BotAuditResult::Allowed => "DiscordBotAuditResultAllowed",
        BotAuditResult::Denied => "DiscordBotAuditResultDenied",
        BotAuditResult::Throttled => "DiscordBotAuditResultThrottled",
        BotAuditResult::LockedOut => "DiscordBotAuditResultLockedOut",
        BotAuditResult::Executed => "DiscordBotAuditResultExecuted",
        BotAuditResult::Failed => "DiscordBotAuditResultFailed",
        BotAuditResult::Cancelled => "DiscordBotAuditResultCancelled",
    })
}

/// The steps of the setup help (`DiscordBotHelp.StepCount`).
pub const STEP_COUNT: usize = 12;

/// One step of the setup help: a title, a few short paragraphs and an optional tip (`DiscordBotHelpStep`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpStep {
    pub number: usize,
    pub title: &'static str,
    pub paragraphs: Vec<&'static str>,
    /// Empty: no tip.
    pub hint: &'static str,
}

impl HelpStep {
    /// "Step 3" (`Label`).
    pub fn label(&self, l: Lang) -> String {
        l.tf("DiscordBotHelpStepLabel", &[&self.number])
    }
}

/// What the help is about and what is needed (`DiscordBotHelp.Intro`).
pub fn help_intro(l: Lang) -> Vec<&'static str> {
    paragraphs(help_text(l, "DiscordBotHelpIntro"))
}

/// What to click in the Discord developer portal, in Discord and here, step by step (`DiscordBotHelp.Steps`).
pub fn help_steps(l: Lang) -> Vec<HelpStep> {
    (1..=STEP_COUNT)
        .map(|number| HelpStep {
            number,
            title: help_text(l, &format!("DiscordBotHelpStep{number}Title")),
            paragraphs: paragraphs(help_text(l, &format!("DiscordBotHelpStep{number}Text"))),
            hint: help_text(l, &format!("DiscordBotHelpStep{number}Hint")),
        })
        .collect()
}

/// A resource, empty when no language has it (`ResourceManager.GetString(...) ?? ""`).
fn help_text(l: Lang, key: &str) -> &'static str {
    if trebuchet_i18n::has(Lang::En, key) { l.tr(key) } else { "" }
}

/// Paragraphs are separated by line breaks in the resource.
fn paragraphs(text: &'static str) -> Vec<&'static str> {
    text.split('\n').map(str::trim).filter(|p| !p.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use trebuchet_discord::audit::BotAuditResult as R;

    const ISSUES: [BotConfigIssueKind; 11] = [
        BotConfigIssueKind::GuildMissing,
        BotConfigIssueKind::SuperAdminMissing,
        BotConfigIssueKind::InvalidId,
        BotConfigIssueKind::NoRoles,
        BotConfigIssueKind::EveryoneRole,
        BotConfigIssueKind::InvalidLimit,
        BotConfigIssueKind::InvalidPostponeChoices,
        BotConfigIssueKind::UnknownCommand,
        BotConfigIssueKind::InvalidUrl,
        BotConfigIssueKind::InvalidName,
        BotConfigIssueKind::BotNameLength,
    ];
    const KINDS: [BotCheckKind; 9] = [
        BotCheckKind::Token,
        BotCheckKind::Settings,
        BotCheckKind::Guild,
        BotCheckKind::Roles,
        BotCheckKind::EveryoneRole,
        BotCheckKind::OtherGuilds,
        BotCheckKind::AdministratorPermission,
        BotCheckKind::Channel,
        BotCheckKind::Connection,
    ];
    const STATUSES: [BotCheckStatus; 3] = [BotCheckStatus::Ok, BotCheckStatus::Warning, BotCheckStatus::Error];

    /// A text that is there (not the key of a missing resource). English texts may equal the name of the value
    /// ("Stopped"); German and French ones never do, so a text that falls back to the name is caught there.
    fn has_text(l: Lang, text: &str, name: &str, what: &str) {
        assert!(!text.trim().is_empty() && !text.starts_with("DiscordBot"), "{what} has a {l:?} text");
        assert!(l == Lang::En || text != name, "{what} has a {l:?} text of its own");
    }

    #[test]
    fn every_text_is_there_in_every_language() {
        let keys: Vec<&str> = trebuchet_i18n::keys().filter(|k| k.starts_with("DiscordBot")).collect();
        assert!(keys.len() > 150, "The panel texts are in the resources");
        for lang in [Lang::De, Lang::Fr] {
            let missing: Vec<&&str> = keys.iter().filter(|k| !trebuchet_i18n::has(lang, k)).take(10).collect();
            assert!(missing.is_empty(), "Panel texts without {lang:?} translation: {missing:?}");
        }
        for l in [Lang::En, Lang::De, Lang::Fr] {
            for kind in ISSUES {
                let issue = BotConfigIssue { kind, detail: String::new() };
                has_text(l, &super::issue(l, &issue), &format!("{kind:?}"), &format!("Issue {kind:?}"));
            }
            for s in [
                DiscordBotState::Stopped,
                DiscordBotState::Starting,
                DiscordBotState::Connected,
                DiscordBotState::Stopping,
                DiscordBotState::Error,
            ] {
                has_text(l, state(l, s), &format!("{s:?}"), &format!("State {s:?}"));
            }
            for p in [
                DiscordBotProblem::NoToken,
                DiscordBotProblem::InvalidSettings,
                DiscordBotProblem::TokenInUse,
                DiscordBotProblem::LoginFailed,
                DiscordBotProblem::GuildNotFound,
                DiscordBotProblem::ConnectionLost,
                DiscordBotProblem::Unknown,
                DiscordBotProblem::CommandsNotRegistered,
            ] {
                has_text(l, problem(l, p), &format!("{p:?}"), &format!("Problem {p:?}"));
            }
            assert!(problem(l, DiscordBotProblem::None).is_empty(), "No problem, no text");
            let mut checks = HashSet::new();
            for kind in KINDS {
                for status in STATUSES {
                    let text = check(l, kind, status);
                    has_text(l, text, &format!("{kind:?}"), &format!("Check {kind:?} {status:?}"));
                    checks.insert(text);
                }
            }
            assert_eq!(checks.len(), KINDS.len() * STATUSES.len(), "Every check result has its own text");
            for c in BotCommand::ALL {
                has_text(l, command(l, c), c.name(), &format!("Command {c:?}"));
                has_text(l, command_description(l, c), c.name(), &format!("Command {c:?} text"));
            }
            for v in [BotLevel::Read, BotLevel::Manage, BotLevel::Critical, BotLevel::SuperAdmin] {
                has_text(l, level(l, v), &format!("{v:?}"), &format!("Level {v:?}"));
                has_text(l, level_description(l, v), &format!("{v:?}"), &format!("Level {v:?} text"));
            }
            for r in [R::Allowed, R::Denied, R::Throttled, R::LockedOut, R::Executed, R::Failed, R::Cancelled] {
                has_text(l, audit_result(l, r), r.name(), &format!("Audit result {r:?}"));
            }
            for r in [
                BotIdInputResult::Invalid,
                BotIdInputResult::Duplicate,
                BotIdInputResult::EveryoneRole,
                BotIdInputResult::LooksLikeToken,
            ] {
                has_text(l, id_input(l, r), &format!("{r:?}"), &format!("ID input {r:?}"));
            }
            assert!(id_input(l, BotIdInputResult::Added).is_empty());
        }
        assert!(Lang::De.tr("DiscordBotSecurityNotice").contains("UND"), "German texts are German");
    }

    #[test]
    fn the_setup_help_has_every_step_in_every_language() {
        let english = help_steps(Lang::En);
        let english_intro = help_intro(Lang::En);
        for l in [Lang::En, Lang::De, Lang::Fr] {
            let steps = help_steps(l);
            assert!(steps.len() == STEP_COUNT && steps.iter().map(|s| s.number).eq(1..=STEP_COUNT));
            assert!(
                steps.iter().all(|s| s.title.len() > 3
                    && !s.paragraphs.is_empty()
                    && s.paragraphs.iter().all(|p| p.len() > 20 && !p.contains('\n'))),
                "The setup help has all steps with title and text in {l:?}"
            );
            assert!(
                steps.iter().all(|s| s.hint.is_empty() == matches!(s.number, 2 | 8 | 11)),
                "The setup help tips are where they belong in {l:?}"
            );
            assert!(!help_intro(l).is_empty() && steps.iter().all(|s| s.label(l).contains(&s.number.to_string())));
            if l != Lang::En {
                assert!(
                    steps.iter().zip(&english).all(|(a, b)| a.paragraphs[0] != b.paragraphs[0])
                        && help_intro(l)[0] != english_intro[0],
                    "The setup help is translated to {l:?}"
                );
            }
        }
        assert_eq!(SETUP_GUIDE_URL, "https://github.com/Midnight-Vortex/Trebuchet/blob/master/docs/INSTALLME.md");
    }

    #[test]
    fn issues_name_their_field_and_never_a_secret() {
        let l = Lang::En;
        assert_eq!(
            localize_detail(l, "CooldownSeconds: 0 (1-300)"),
            format!("{}: 0 (1-300)", l.tr("DiscordBotCooldown"))
        );
        assert_eq!(localize_detail(l, "GuildId"), l.tr("DiscordBotGuild"));
        assert_eq!(localize_detail(l, "Something: 3"), "Something: 3");
        let choices = BotConfigIssue { kind: BotConfigIssueKind::InvalidPostponeChoices, detail: "15,abc".into() };
        assert_eq!(issue(l, &choices), l.tr("DiscordBotIssueInvalidPostponeChoices"));
        let token = ["MTIzNDU2Nzg5MDEyMzQ1Njc4", "GabcDE", "abcdefghijklmnopqrstuvwxyz0123456789ABCD"].join(".");
        let leaked = BotConfigIssue { kind: BotConfigIssueKind::InvalidName, detail: format!("CommunityName {token}") };
        assert!(!issue(l, &leaked).contains(&token));
        let item = BotCheckItem::new(BotCheckKind::Token, BotCheckStatus::Error, format!("login with {token}"));
        assert!(!check_line(l, &item).contains(&token), "A check detail never shows the token");
        let plain = BotCheckItem::new(BotCheckKind::Guild, BotCheckStatus::Ok, "");
        assert_eq!(check_line(l, &plain), l.tr("DiscordBotCheckGuildOk"));
    }
}
