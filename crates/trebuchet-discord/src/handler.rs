//! Everything that happens after Discord delivered a command, click, menu choice or window (port of
//! `BotInteractionHandler.cs`), without any Discord type: gate, questions, the action through
//! [`BotActions`], audit, answer.
//!
//! Order for every request: read what was asked (no decision yet) → the gate (server, channel, user ID and role, command
//! switch, level, wait and limits) → validate the inputs → ask a question or act → audit → answer. A user who is not
//! allowed gets the same neutral answer whatever was asked.

use crate::actions::{BotActionOutcome, BotActionResult, BotActions};
use crate::audit::{BotAuditEntry, BotAuditLog, BotAuditResult};
use crate::authorizer::BotRequest;
use crate::command::{BotCommand, CANCEL_HOLD_MINUTES, bot_id, needs_confirmation};
use crate::config::HARD_MAX_PAUSE_MINUTES;
use crate::gate::{BotGuard, BotGuardOutcome, BotThrottle, GateStep};
use crate::input_rules::{
    MAX_REASON_LENGTH, delay_choices, max_delay_minutes, sanitize_launcher_reason, try_parse_delay_choice,
    try_parse_instance, try_parse_minutes, try_parse_postpone_choice,
};
use crate::interaction::{
    BotChoice, BotError, BotInteraction, BotInteractionKind, BotQuestion, BotReasonModal, BotReply, BotResponder,
    BotSettings, REASON_FIELD,
};
use crate::policy::BotPolicy;
use crate::questions::{
    BotCustomIdKind, BotPending, BotPendingActions, BotPendingKind, BotPostponeBudget, DEFAULT_QUESTION_LIFETIME,
    PendingQuestion, custom_id,
};
use crate::status_message::build_status_message;
use crate::texts::{BotMessages, BotTexts};
use crate::util::{Clock, format_template, total_minutes};
use chrono::TimeDelta;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MAX_EMBEDS: usize = 10;
const SELECT_LIFETIME: TimeDelta = TimeDelta::minutes(2);
// The window for the reason stays open while someone types.
const REASON_LIFETIME: TimeDelta = TimeDelta::minutes(5);

/// The type of an option of a slash command (port of `BotOptionType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotOptionType {
    /// A whole number.
    Integer,
    /// A text.
    String,
}

/// An option of a slash command (port of `BotSlashOption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSlashOption {
    /// Its name.
    pub name: &'static str,
    /// Its description.
    pub description: &'static str,
    /// Its type.
    pub kind: BotOptionType,
    /// Required.
    pub required: bool,
    /// Smallest number.
    pub min: Option<i64>,
    /// Largest number.
    pub max: Option<i64>,
}

/// A slash command or sub command (port of `BotSlashCommand`): `path` is "status", "restart postpone", "bot channel set".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSlashCommand {
    /// The path.
    pub path: &'static str,
    /// Its description.
    pub description: &'static str,
    /// Its options.
    pub options: Vec<BotSlashOption>,
}

fn instance_option(required: bool) -> BotSlashOption {
    BotSlashOption {
        name: "instance",
        description: "Server instance number",
        kind: BotOptionType::Integer,
        required,
        min: Some(0),
        max: Some(99),
    }
}

fn delay_option(command: BotCommand) -> BotSlashOption {
    BotSlashOption {
        name: "delay",
        description: "Warning time in minutes (default: from the settings)",
        kind: BotOptionType::Integer,
        required: false,
        min: Some(0),
        max: Some(max_delay_minutes(command) as i64),
    }
}

/// The slash commands the Discord layer registers for the server (`SlashCommands`): names and options, no logic.
pub fn slash_commands() -> Vec<BotSlashCommand> {
    vec![
        BotSlashCommand {
            path: "status",
            description: "Show the state of the servers",
            options: vec![instance_option(false)],
        },
        BotSlashCommand {
            path: "restart postpone",
            description: "Postpone a pending restart, stop or update",
            options: vec![
                instance_option(true),
                BotSlashOption {
                    name: "minutes",
                    description: "Minutes to postpone",
                    kind: BotOptionType::Integer,
                    required: true,
                    min: Some(1),
                    max: Some(HARD_MAX_PAUSE_MINUTES as i64),
                },
                BotSlashOption {
                    name: "reason",
                    description: "Reason (only for the log)",
                    kind: BotOptionType::String,
                    required: false,
                    min: None,
                    max: None,
                },
            ],
        },
        BotSlashCommand {
            path: "restart resume",
            description: "End a postponement: automatic restarts run again",
            options: vec![instance_option(true)],
        },
        BotSlashCommand {
            path: "restart cancel",
            description: "Cancel the restart or stop that is counting down",
            options: vec![instance_option(true)],
        },
        BotSlashCommand {
            path: "restart now",
            description: "Restart a server (players are warned first)",
            options: vec![instance_option(true), delay_option(BotCommand::RestartNow)],
        },
        BotSlashCommand {
            path: "stop",
            description: "Stop a server (players are warned first)",
            options: vec![instance_option(true), delay_option(BotCommand::Stop)],
        },
        BotSlashCommand { path: "start", description: "Start a stopped server", options: vec![instance_option(true)] },
        BotSlashCommand { path: "update", description: "Check for updates and install them", options: vec![] },
        BotSlashCommand {
            path: "updatecheck",
            description: "Check for mod and server updates (installs nothing)",
            options: vec![],
        },
        BotSlashCommand {
            path: "bot channel set",
            description: "Make this channel the admin channel of the bot",
            options: vec![],
        },
    ]
}

fn command_of_path(path: &str) -> Option<BotCommand> {
    Some(match path {
        "status" => BotCommand::Status,
        "restart postpone" => BotCommand::Postpone,
        "restart resume" => BotCommand::Resume,
        "restart cancel" => BotCommand::Cancel,
        "restart now" => BotCommand::RestartNow,
        "stop" => BotCommand::Stop,
        "start" => BotCommand::Start,
        "update" => BotCommand::Update,
        "updatecheck" => BotCommand::CheckUpdates,
        "bot channel set" => BotCommand::SetChannel,
        _ => return None,
    })
}

/// Called after an action changed something, so the status messages can be refreshed at once (`AfterAction`).
pub type AfterAction = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Initial,
    Confirm,
    Cancel,
    PostponeChoice,
    ReasonSubmit,
}

#[derive(Debug, Clone)]
struct Ask {
    command: BotCommand,
    guard_command: BotCommand,
    step: Step,
    instance: Option<i32>,
    follow_up: bool,
    unknown: bool,
    expired: bool,
    update_message: bool,
    pending: Option<BotPending>,
    raw_instance: Option<i64>,
    raw_minutes: Option<i64>,
    raw_delay: Option<i64>,
    reason: Option<String>,
    parameters: String,
    count_denial: bool,
    not_final: bool,
}

impl Ask {
    fn unknown(update: bool) -> Self {
        Ask {
            command: BotCommand::Status,
            guard_command: BotCommand::Status,
            step: Step::Initial,
            instance: None,
            follow_up: false,
            unknown: true,
            expired: false,
            update_message: update,
            pending: None,
            raw_instance: None,
            raw_minutes: None,
            raw_delay: None,
            reason: None,
            parameters: "unknown".into(),
            count_denial: true,
            not_final: false,
        }
    }
}

/// The handler of interactions (port of `BotInteractionHandler`).
pub struct BotInteractionHandler {
    actions: Arc<dyn BotActions>,
    guard: Arc<BotGuard>,
    pending: Arc<BotPendingActions>,
    audit: Arc<BotAuditLog>,
    settings: Arc<dyn BotSettings>,
    clock: Clock,
    budget: BotPostponeBudget,
    /// How long a command waits for the launcher before it answers "running" (15 s); the action itself continues.
    pub action_timeout: Duration,
    after_action: Mutex<Option<AfterAction>>,
}

impl BotInteractionHandler {
    /// A handler working with these parts.
    pub fn new(
        actions: Arc<dyn BotActions>,
        guard: Arc<BotGuard>,
        pending: Arc<BotPendingActions>,
        audit: Arc<BotAuditLog>,
        settings: Arc<dyn BotSettings>,
        clock: Clock,
    ) -> Self {
        Self {
            actions,
            guard,
            pending,
            audit,
            settings,
            clock,
            budget: BotPostponeBudget::new(),
            action_timeout: Duration::from_secs(15),
            after_action: Mutex::new(None),
        }
    }

    /// Sets what runs after an action changed something (`AfterAction`).
    pub fn set_after_action(&self, after: Option<AfterAction>) {
        if let Ok(mut slot) = self.after_action.lock() {
            *slot = after;
        }
    }

    /// Handles one interaction (`HandleAsync`). Never fails: whatever goes wrong is answered with a neutral message and
    /// logged.
    pub async fn handle(&self, interaction: &BotInteraction, responder: &dyn BotResponder, token: &CancellationToken) {
        let policy = self.settings.policy();
        let messages = BotMessages::for_language(policy.as_deref().map(|p| p.language.as_str()));
        let update = interaction.kind != BotInteractionKind::Slash && is_own_question(&interaction.name);
        if let Err(error) = self.handle_core(interaction, responder, token).await {
            if token.is_cancelled() {
                return;
            }
            tracing::error!("Handling a Discord interaction failed: {error}");
            let _ = answer(responder, BotReply::text(messages.failed), update).await;
        }
    }

    async fn handle_core(
        &self,
        i: &BotInteraction,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let policy = self.settings.policy();
        let messages = BotMessages::for_language(policy.as_deref().map(|p| p.language.as_str()));
        let now = (self.clock)();

        // 1. Read what was asked. No decision is made on it yet.
        let ask = self.read(i, now, policy.as_deref());

        // 2. The gate: nothing below runs for anyone it does not let through.
        let request = BotRequest {
            user_id: i.user_id,
            guild_id: i.guild_id,
            channel_id: i.channel_id,
            role_ids: Some(i.role_ids.clone()),
            is_human: i.is_human,
            command: ask.guard_command,
            interaction_id: i.interaction_id,
        };
        let step = GateStep { follow_up: ask.follow_up, count_denial: ask.count_denial, final_step: !ask.not_final };
        let gate = self.guard.evaluate(policy.as_deref(), &request, ask.instance, step);
        match gate.outcome {
            BotGuardOutcome::Ignored => return Ok(()),
            BotGuardOutcome::Denied => {
                self.audit(i, BotAuditResult::Denied, &ask, &gate.reason.to_string());
                if gate.locked_out_now {
                    self.audit(i, BotAuditResult::LockedOut, &ask, "too many refused requests");
                }
                return answer(responder, BotReply::text(messages.no_permission), ask.update_message).await;
            }
            BotGuardOutcome::Throttled => {
                self.audit(i, BotAuditResult::Throttled, &ask, &gate.throttle.to_string());
                let text =
                    if gate.throttle == BotThrottle::CriticalLimit { messages.critical_limit } else { messages.wait };
                return answer(responder, BotReply::text(text), ask.update_message).await;
            }
            BotGuardOutcome::Allowed => {}
        }

        // From here on the user may use ask.guard_command (the baseline Status for unknown requests).
        let Some(policy) = policy else { return Ok(()) };
        self.audit(i, BotAuditResult::Allowed, &ask, "");

        if ask.unknown || ask.expired {
            // An expired question (often the second click of a double click) is answered as a new message: replacing the
            // private message would overwrite the result the first click showed.
            let text = if ask.expired { messages.expired } else { messages.unknown_request };
            return answer(responder, BotReply::text(text), ask.update_message && !ask.expired).await;
        }

        // 3. Act on it.
        match ask.step {
            Step::Cancel => {
                answer(responder, BotReply::text(messages.cancelled), true).await?;
                self.audit(i, BotAuditResult::Cancelled, &ask, "");
                return Ok(());
            }
            Step::Confirm => return self.confirmed(i, &ask, &policy, messages, responder, token).await,
            Step::PostponeChoice => return self.choice_picked(i, &ask, &policy, messages, responder).await,
            Step::ReasonSubmit => return self.reason_submitted(i, &ask, &policy, messages, responder, token).await,
            Step::Initial => {}
        }

        match ask.command {
            BotCommand::Status => self.status(i, &ask, &policy, messages, responder, token).await,
            BotCommand::Postpone => self.postpone(i, &ask, &policy, messages, responder, token).await,
            BotCommand::Resume | BotCommand::Cancel => match ask.instance {
                None => answer(responder, instance_error(&ask, messages), false).await,
                Some(instance) => {
                    self.run(i, &ask, ask.command, instance, 0, &policy, messages, responder, false, token, None).await
                }
            },
            BotCommand::CheckUpdates => {
                self.run(i, &ask, BotCommand::CheckUpdates, -1, 0, &policy, messages, responder, false, token, None)
                    .await
            }
            BotCommand::RestartNow | BotCommand::Stop if i.kind == BotInteractionKind::Button => {
                // The buttons of the status message ask for the warning time first, like the dialog in Trebuchet.
                self.ask_delay(i, &ask, messages, responder, token).await
            }
            _ => self.ask_confirmation(i, &ask, &policy, messages, responder, token).await,
        }
    }

    // ---- reading the request

    fn read(&self, i: &BotInteraction, now: crate::util::UtcTime, policy: Option<&BotPolicy>) -> Ask {
        let count = self.actions.instance_count();
        let raw = |key: &str| i.numbers.get(key).copied();
        let text = |key: &str| i.texts.get(key).map(String::as_str);
        let managed = |instance: i32| policy.is_none_or(|p| p.is_managed(instance));

        if i.kind == BotInteractionKind::Slash {
            let path = i.name.trim().to_lowercase();
            let Some(command) = command_of_path(&path) else {
                return Ask::unknown(false);
            };
            let raw_instance = raw("instance");
            let instance = raw_instance.and_then(|r| try_parse_instance(r, count)).filter(|x| managed(*x));
            // The reason goes on to the launcher (its macros): only plain words.
            let reason = sanitize_launcher_reason(text("reason"));
            let parameters = describe(raw_instance, raw("minutes"), raw("delay"), Some(&reason));
            return Ask {
                command,
                guard_command: command,
                step: Step::Initial,
                instance,
                follow_up: false,
                unknown: false,
                expired: false,
                update_message: false,
                pending: None,
                raw_instance,
                raw_minutes: raw("minutes"),
                raw_delay: raw("delay"),
                reason: Some(reason),
                parameters,
                count_denial: true,
                not_final: false,
            };
        }

        let Some(parsed) = custom_id::parse(Some(&i.name), count) else {
            // Maybe an old button of an instance that does not exist any more: same neutral handling.
            return Ask::unknown(is_own_question(&i.name));
        };
        // Only the window answers with a reason ID and only a window may.
        if (parsed.kind == BotCustomIdKind::ReasonModal) != (i.kind == BotInteractionKind::Modal) {
            return Ask::unknown(is_own_question(&i.name));
        }
        if parsed.kind == BotCustomIdKind::Action {
            let command = parsed.command;
            return Ask {
                command,
                guard_command: command,
                step: Step::Initial,
                instance: Some(parsed.instance).filter(|x| managed(*x)),
                follow_up: false,
                unknown: false,
                expired: false,
                update_message: false,
                pending: None,
                raw_instance: Some(parsed.instance as i64),
                raw_minutes: None,
                raw_delay: None,
                reason: Some(String::new()),
                parameters: describe(Some(parsed.instance as i64), None, None, Some("")),
                count_denial: true,
                not_final: false,
            };
        }
        let (step, pending_kind, kind_name) = match parsed.kind {
            BotCustomIdKind::Confirm => (Step::Confirm, BotPendingKind::Confirm, "Confirm"),
            BotCustomIdKind::Cancel => (Step::Cancel, BotPendingKind::Confirm, "Cancel"),
            BotCustomIdKind::ReasonModal => (Step::ReasonSubmit, BotPendingKind::Reason, "ReasonModal"),
            _ => (Step::PostponeChoice, BotPendingKind::Menu, "PostponeSelect"),
        };
        // A code only answers the question it was made for; a menu may be answered again (the window may have been closed).
        let consume = pending_kind != BotPendingKind::Menu;
        let Some(pending) = self.pending.try_take(Some(&parsed.nonce), i.user_id, now, pending_kind, consume) else {
            // Expired, used before, or not this user's: the user is still checked as a user of the bot.
            let mut ask = Ask::unknown(true);
            ask.unknown = false;
            ask.expired = true;
            ask.step = step;
            ask.follow_up = true;
            ask.parameters = format!("code={kind_name}");
            ask.count_denial = false;
            return ask;
        };
        // A cancel is no action: it must not use up a limit of the command it cancels. Cancelling the channel command is
        // checked as that command: it works from outside the current admin channel too.
        let guard_command = if step == Step::Cancel {
            if pending.command == BotCommand::SetChannel { BotCommand::SetChannel } else { BotCommand::Status }
        } else {
            pending.command
        };
        let instance = Some(pending.instance).filter(|x| *x >= 0 && *x < count && managed(*x));
        // What was typed into the window: a free text, cleaned, and last in the audit line.
        let typed = (step == Step::ReasonSubmit).then(|| sanitize_launcher_reason(text(REASON_FIELD)));
        let step_name = match step {
            Step::ReasonSubmit => "Reason",
            Step::Confirm => "Confirm",
            Step::Cancel => "Cancel",
            Step::PostponeChoice => "PostponeChoice",
            Step::Initial => "Initial",
        };
        let mut parameters = describe(Some(pending.instance as i64), Some(pending.minutes as i64), None, Some(""));
        parameters =
            if parameters.is_empty() { format!("step={step_name}") } else { format!("{parameters} step={step_name}") };
        if let Some(reason) = typed.as_deref().filter(|t| !t.is_empty()) {
            parameters.push_str(&format!(" reason={reason}"));
        }
        Ask {
            command: pending.command,
            guard_command,
            step,
            instance,
            follow_up: true,
            unknown: false,
            expired: false,
            update_message: true,
            raw_instance: Some(pending.instance as i64),
            raw_minutes: Some(pending.minutes as i64),
            raw_delay: None,
            reason: typed,
            parameters,
            count_denial: step != Step::Cancel,
            // The menu only opens the window for the reason: the action is the entry of the reason.
            not_final: step == Step::PostponeChoice,
            pending: Some(pending),
        }
    }

    // ---- commands

    async fn status(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        if ask.raw_instance.is_some() && ask.instance.is_none() {
            return answer(responder, BotReply::text(messages.unknown_server), false).await;
        }
        let statuses = self.actions.statuses(token).await;
        let texts = BotTexts::for_language(Some(&policy.language));
        let now = (self.clock)();
        let embeds: Vec<_> = statuses
            .iter()
            .filter(|x| policy.is_managed(x.instance) && ask.instance.is_none_or(|i| x.instance == i))
            .take(MAX_EMBEDS)
            .map(|x| build_status_message(x, texts, now))
            .collect();
        let count = embeds.len();
        let text = if embeds.is_empty() { messages.no_servers } else { messages.status_title };
        answer(responder, BotReply { text: text.into(), embeds: Some(embeds), question: None }, false).await?;
        self.audit(i, BotAuditResult::Executed, ask, &format!("{count} servers"));
        Ok(())
    }

    async fn postpone(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let Some(instance) = ask.instance else {
            return answer(responder, instance_error(ask, messages), false).await;
        };
        if i.kind == BotInteractionKind::Slash {
            let Some(minutes) = ask.raw_minutes.and_then(|raw| try_parse_minutes(raw, policy)) else {
                return answer(responder, BotReply::text(messages.invalid_input), false).await;
            };
            let reason = ask.reason.clone();
            return self
                .run(
                    i,
                    ask,
                    BotCommand::Postpone,
                    instance,
                    minutes,
                    policy,
                    messages,
                    responder,
                    false,
                    token,
                    reason.as_deref(),
                )
                .await;
        }
        // The button of the status message: the user picks the minutes from the offered ones.
        let nonce = self.pending.create(
            PendingQuestion {
                lifetime: SELECT_LIFETIME,
                channel_id: i.channel_id.unwrap_or(0),
                kind: BotPendingKind::Menu,
                ..PendingQuestion::confirm(i.user_id, BotCommand::Postpone, instance)
            },
            (self.clock)(),
        );
        let choices = policy
            .postpone_choices
            .iter()
            .map(|m| BotChoice { label: messages.format_minutes(*m), value: m.to_string() })
            .collect();
        let question = BotQuestion::Select { nonce, placeholder: messages.postpone_placeholder.into(), choices };
        answer(
            responder,
            BotReply { text: messages.postpone_placeholder.into(), embeds: None, question: Some(question) },
            false,
        )
        .await
    }

    async fn ask_delay(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let Some(instance) = ask.instance else {
            return answer(responder, instance_error(ask, messages), false).await;
        };
        let command = ask.command;
        let nonce = self.pending.create(
            PendingQuestion {
                lifetime: SELECT_LIFETIME,
                channel_id: i.channel_id.unwrap_or(0),
                kind: BotPendingKind::Menu,
                ..PendingQuestion::confirm(i.user_id, command, instance)
            },
            (self.clock)(),
        );
        let choices = delay_choices(command)
            .iter()
            .map(|m| BotChoice {
                label: if *m == 0 { messages.now_choice.to_string() } else { messages.format_minutes(*m) },
                value: m.to_string(),
            })
            .collect();
        let template =
            if command == BotCommand::RestartNow { messages.ask_restart_delay } else { messages.ask_stop_delay };
        let text = format_template(template, &[&self.server_label(instance, token).await]);
        let question = BotQuestion::Select { nonce, placeholder: messages.delay_placeholder.into(), choices };
        answer(responder, BotReply { text, embeds: None, question: Some(question) }, false).await
    }

    // The answer of a menu: the minutes of a postponement or the warning time of a restart or stop. It is answered with the
    // window for the reason; submitting that window is the last step.
    async fn choice_picked(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
    ) -> Result<(), BotError> {
        let asked_elsewhere =
            ask.pending.as_ref().is_some_and(|p| p.channel_id != 0 && i.channel_id != Some(p.channel_id));
        let mut minutes = None;
        if ask.instance.is_some() && i.kind == BotInteractionKind::Select && !asked_elsewhere && i.values.len() == 1 {
            let picked = Some(i.values[0].as_str());
            minutes = match ask.command {
                BotCommand::RestartNow | BotCommand::Stop => try_parse_delay_choice(picked, ask.command),
                BotCommand::Postpone => try_parse_postpone_choice(picked, policy),
                _ => None,
            };
        }
        let (Some(minutes), Some(instance)) = (minutes, ask.instance) else {
            return answer(responder, BotReply::text(messages.invalid_input), true).await;
        };
        let time = if ask.command == BotCommand::Postpone || minutes > 0 {
            messages.format_minutes(minutes)
        } else {
            messages.now_choice.into()
        };
        let template = match ask.command {
            BotCommand::RestartNow => messages.modal_restart,
            BotCommand::Stop => messages.modal_stop,
            _ => messages.modal_postpone,
        };
        let nonce = self.pending.create(
            PendingQuestion {
                lifetime: REASON_LIFETIME,
                minutes,
                channel_id: i.channel_id.unwrap_or(0),
                kind: BotPendingKind::Reason,
                ..PendingQuestion::confirm(i.user_id, ask.command, instance)
            },
            (self.clock)(),
        );
        let modal = BotReasonModal {
            nonce: nonce.clone(),
            title: format_template(template, &[&time]),
            label: messages.reason_label.into(),
            placeholder: messages.reason_placeholder.into(),
            max_length: MAX_REASON_LENGTH,
        };
        if !responder.show_modal(modal).await? {
            // Too slow (Discord was answered already) or no connection: nothing is done, the user starts again.
            self.pending.discard(Some(&nonce), i.user_id);
            return answer(responder, BotReply::text(messages.failed), true).await;
        }
        Ok(())
    }

    // The window for the reason was submitted (empty or not): the action runs now, there is no further confirmation.
    async fn reason_submitted(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let Some(pending) = ask.pending.as_ref() else { return Ok(()) };
        // The answer only counts from the channel the question was asked in.
        if pending.channel_id != 0 && i.channel_id != Some(pending.channel_id) {
            self.audit(i, BotAuditResult::Denied, ask, "WrongChannel");
            return answer(responder, BotReply::text(messages.no_permission), true).await;
        }
        let Some(instance) = ask.instance else {
            return answer(responder, BotReply::text(messages.unknown_server), true).await;
        };
        // The numbers are checked again: the settings may have changed while the window was open.
        let value = pending.minutes.to_string();
        let minutes = match pending.command {
            BotCommand::RestartNow | BotCommand::Stop => try_parse_delay_choice(Some(&value), pending.command),
            BotCommand::Postpone => try_parse_postpone_choice(Some(&value), policy),
            _ => None,
        };
        let Some(minutes) = minutes else {
            return answer(responder, BotReply::text(messages.invalid_input), true).await;
        };
        let reason = ask.reason.clone();
        self.run(
            i,
            ask,
            pending.command,
            instance,
            minutes,
            policy,
            messages,
            responder,
            true,
            token,
            reason.as_deref(),
        )
        .await
    }

    async fn ask_confirmation(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let command = ask.command;
        if !needs_confirmation(command) {
            return answer(responder, BotReply::text(messages.unknown_request), false).await;
        }
        let mut instance = ask.instance.unwrap_or(-1);
        let mut delay_minutes = 0;
        if matches!(command, BotCommand::RestartNow | BotCommand::Stop | BotCommand::Start) {
            let Some(checked) = ask.instance else {
                return answer(responder, instance_error(ask, messages), false).await;
            };
            instance = checked;
            if command != BotCommand::Start {
                delay_minutes = total_minutes(policy.action_delay).round_ties_even() as i32;
                if let Some(raw) = ask.raw_delay {
                    if raw < 0 || raw > max_delay_minutes(command) as i64 {
                        return answer(responder, BotReply::text(messages.invalid_input), false).await;
                    }
                    delay_minutes = raw as i32;
                }
            }
        }
        if command == BotCommand::SetChannel && !i.channel_id.is_some_and(bot_id::is_valid) {
            return answer(responder, BotReply::text(messages.invalid_input), false).await;
        }
        let server = if instance >= 0 { self.server_label(instance, token).await } else { String::new() };
        let warning =
            if delay_minutes == 0 { messages.now.to_string() } else { messages.format_minutes(delay_minutes) };
        let text = match command {
            BotCommand::RestartNow => format_template(messages.ask_restart, &[&server, &warning]),
            BotCommand::Stop => format_template(messages.ask_stop, &[&server, &warning]),
            BotCommand::Start => format_template(messages.ask_start, &[&server]),
            BotCommand::Update => messages.ask_update.to_string(),
            _ => messages.ask_channel.to_string(),
        };
        let nonce = self.pending.create(
            PendingQuestion {
                lifetime: DEFAULT_QUESTION_LIFETIME,
                minutes: delay_minutes,
                channel_id: i.channel_id.unwrap_or(0),
                kind: BotPendingKind::Confirm,
                ..PendingQuestion::confirm(i.user_id, command, instance)
            },
            (self.clock)(),
        );
        let question = BotQuestion::Confirm {
            nonce,
            confirm_label: messages.confirm.into(),
            cancel_label: messages.cancel.into(),
        };
        answer(responder, BotReply { text, embeds: None, question: Some(question) }, false).await
    }

    async fn confirmed(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        token: &CancellationToken,
    ) -> Result<(), BotError> {
        let Some(pending) = ask.pending.as_ref() else { return Ok(()) };
        // The answer only counts from the channel the question was asked in.
        if pending.channel_id != 0 && i.channel_id != Some(pending.channel_id) {
            self.audit(i, BotAuditResult::Denied, ask, "WrongChannel");
            return answer(responder, BotReply::text(messages.no_permission), true).await;
        }
        match pending.command {
            BotCommand::SetChannel => {
                if !bot_id::is_valid(pending.channel_id) {
                    return answer(responder, BotReply::text(messages.invalid_input), true).await;
                }
                self.settings.set_admin_channel(pending.channel_id).await?;
                self.audit(i, BotAuditResult::Executed, ask, "admin channel set");
                answer(responder, BotReply::text(messages.done_channel), true).await?;
                self.refresh();
                Ok(())
            }
            BotCommand::Update => {
                self.run(i, ask, BotCommand::Update, -1, 0, policy, messages, responder, true, token, None).await
            }
            BotCommand::RestartNow | BotCommand::Stop | BotCommand::Start => match ask.instance {
                None => answer(responder, BotReply::text(messages.unknown_server), true).await,
                Some(instance) => {
                    self.run(
                        i,
                        ask,
                        pending.command,
                        instance,
                        pending.minutes,
                        policy,
                        messages,
                        responder,
                        true,
                        token,
                        None,
                    )
                    .await
                }
            },
            _ => answer(responder, BotReply::text(messages.unknown_request), true).await,
        }
    }

    // ---- doing it

    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        i: &BotInteraction,
        ask: &Ask,
        command: BotCommand,
        instance: i32,
        mut minutes: i32,
        policy: &BotPolicy,
        messages: &BotMessages,
        responder: &dyn BotResponder,
        update: bool,
        token: &CancellationToken,
        reason: Option<&str>,
    ) -> Result<(), BotError> {
        // The reason the user gave (empty: the reason of the settings of Trebuchet is used). Only the log of a
        // postponement says where it came from.
        let typed = sanitize_launcher_reason(reason);
        let text = if typed.is_empty() { "Discord".to_string() } else { format!("Discord: {typed}") };
        let requested = minutes;
        let mut budget_before = None;
        if command == BotCommand::Cancel && self.is_automatic_countdown(instance, token).await {
            // Cancelling a restart that the schedule or an update started on its own holds the automatic restarts: that
            // counts against the same chain as a postponement.
            let before = self.budget.save(instance);
            budget_before = Some(before);
            let granted = self.reserve_hold(instance, CANCEL_HOLD_MINUTES, policy, token).await;
            if granted < CANCEL_HOLD_MINUTES {
                self.budget.restore(instance, before);
                self.audit(i, BotAuditResult::Throttled, ask, "PostponeLimit");
                return answer(responder, BotReply::text(messages.postpone_limit), update).await;
            }
        }
        if command == BotCommand::Postpone {
            let before = self.budget.save(instance);
            budget_before = Some(before);
            // Postponing can not go on for ever: a chain of postponements ends at the longest one of the settings.
            let granted = self.reserve_postpone(instance, minutes, policy, token).await;
            if granted == 0 {
                self.budget.restore(instance, before);
                self.audit(i, BotAuditResult::Throttled, ask, "PostponeLimit");
                return answer(responder, BotReply::text(messages.postpone_limit), update).await;
            }
            minutes = granted;
        }
        let delay = Duration::from_secs(minutes.max(0) as u64 * 60);

        let actions = self.actions.clone();
        let action_token = token.clone();
        let launcher_reason = typed.clone();
        let mut action = tokio::spawn(async move {
            let t = &action_token;
            match command {
                BotCommand::Postpone => actions.postpone(instance, minutes, &text, t).await,
                BotCommand::Resume => actions.resume(instance, t).await,
                BotCommand::Cancel => actions.cancel(instance, t).await,
                BotCommand::RestartNow => actions.restart(instance, delay, &launcher_reason, t).await,
                BotCommand::Stop => actions.stop(instance, delay, &launcher_reason, t).await,
                BotCommand::Start => actions.start(instance, t).await,
                BotCommand::Update => actions.update(t).await,
                BotCommand::CheckUpdates => actions.check_updates(t).await,
                _ => BotActionResult::failed("not an action"),
            }
        });
        let result = tokio::select! {
            joined = &mut action => match joined {
                Ok(result) => result,
                Err(error) => {
                    tracing::error!("Discord action {command} failed: {error}");
                    BotActionResult::failed("exception")
                }
            },
            () = tokio::time::sleep(self.action_timeout) => {
                // Takes long (e.g. the update): answer now, the action carries on and is logged when it ends.
                let late = self.late_logger(i, ask);
                tokio::spawn(async move {
                    let detail = match action.await {
                        Ok(result) => (result.success(), format!("finished {} {}", result.outcome, result.detail).trim().to_string()),
                        Err(error) => (false, format!("finished with an error ({})", if error.is_panic() { "panic" } else { "cancelled" })),
                    };
                    late(detail.0, &detail.1);
                });
                self.audit(i, BotAuditResult::Executed, ask, "running");
                return answer(responder, BotReply::text(messages.running), update).await;
            }
            () = token.cancelled() => return Ok(()),
        };

        // Refused (busy, not running, failed): nothing was postponed, so none of the budget is used.
        if let Some(before) = budget_before
            && !result.success()
        {
            self.budget.restore(instance, before);
        }
        let outcome = if result.success() { BotAuditResult::Executed } else { BotAuditResult::Failed };
        self.audit(i, outcome, ask, format!("{} {}", result.outcome, result.detail).trim());
        // The launcher names the server when it acted: no further read of the states before the answer.
        let server = if instance < 0 {
            String::new()
        } else if let Some(named) = &result.server_name {
            label_of(instance, Some(named))
        } else {
            self.server_label(instance, token).await
        };
        let mut text = result_text(command, &server, minutes, &result, messages);
        if command == BotCommand::Postpone && result.success() && minutes < requested {
            text = format_template(messages.postponed_limited, &[&messages.format_minutes(minutes)]);
        }
        answer(responder, BotReply::text(text), update).await?;
        if result.success() {
            self.refresh();
        }
        Ok(())
    }

    async fn is_automatic_countdown(&self, instance: i32, token: &CancellationToken) -> bool {
        self.actions.statuses(token).await.iter().any(|x| x.instance == instance && x.automatic)
    }

    async fn reserve_hold(&self, instance: i32, minutes: i32, policy: &BotPolicy, token: &CancellationToken) -> i32 {
        let statuses = self.actions.statuses(token).await;
        let started = statuses.iter().find(|x| x.instance == instance).and_then(|x| x.started);
        self.budget.reserve(instance, started, minutes, policy.max_pause, (self.clock)())
    }

    async fn reserve_postpone(
        &self,
        instance: i32,
        minutes: i32,
        policy: &BotPolicy,
        token: &CancellationToken,
    ) -> i32 {
        let statuses = self.actions.statuses(token).await;
        let status = statuses.iter().find(|x| x.instance == instance);
        let now = (self.clock)();
        // A pending stop or restart countdown is moved back from its end, and so is a pause that already runs: the time
        // that is left counts against the chain like the minutes do.
        let ceil_minutes = |end: crate::util::UtcTime| total_minutes(end - now).ceil() as i32;
        let left = match status {
            Some(s) if s.countdown && s.pending_at.is_some_and(|end| end > now) => {
                ceil_minutes(s.pending_at.unwrap_or(now))
            }
            Some(s) if s.paused_until.is_some_and(|until| until > now) => ceil_minutes(s.paused_until.unwrap_or(now)),
            _ => 0,
        };
        // A server that is not running or not known is refused by the action, which gives the reservation back.
        let granted =
            self.budget.reserve(instance, status.and_then(|s| s.started), minutes + left, policy.max_pause, now);
        (granted - left).max(0)
    }

    fn late_logger(&self, i: &BotInteraction, ask: &Ask) -> impl Fn(bool, &str) + Send + 'static {
        let audit = self.audit.clone();
        let clock = self.clock.clone();
        let entry = self.entry(i, BotAuditResult::Executed, ask, "");
        move |success, detail| {
            let result = if success { BotAuditResult::Executed } else { BotAuditResult::Failed };
            audit.write(BotAuditEntry { time: clock(), result, detail: detail.to_string(), ..entry.clone() });
        }
    }

    // ---- helpers

    /// How a server is named in the answers: the name of the server, the number when the launcher does not answer.
    async fn server_label(&self, instance: i32, token: &CancellationToken) -> String {
        let statuses = self.actions.statuses(token).await;
        label_of(instance, statuses.iter().find(|x| x.instance == instance).map(|x| x.name.as_str()))
    }

    fn refresh(&self) {
        let after = self.after_action.lock().ok().and_then(|a| a.clone());
        if let Some(after) = after {
            after();
        }
    }

    fn entry(&self, i: &BotInteraction, result: BotAuditResult, ask: &Ask, detail: &str) -> BotAuditEntry {
        BotAuditEntry {
            time: (self.clock)(),
            result,
            user_id: i.user_id,
            user_name: i.user_name.clone(),
            guild_id: i.guild_id.unwrap_or(0),
            channel_id: i.channel_id.unwrap_or(0),
            command: (!ask.unknown).then_some(ask.command),
            parameters: ask.parameters.clone(),
            detail: detail.to_string(),
        }
    }

    fn audit(&self, i: &BotInteraction, result: BotAuditResult, ask: &Ask, detail: &str) {
        self.audit.write(self.entry(i, result, ask, detail));
    }
}

fn is_own_question(custom_id: &str) -> bool {
    ["tb1:ok:", "tb1:no:", "tb1:pp:", "tb1:rs:"].iter().any(|p| custom_id.starts_with(p))
}

fn describe(instance: Option<i64>, minutes: Option<i64>, delay: Option<i64>, reason: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(n) = instance {
        parts.push(format!("instance={n}"));
    }
    if let Some(m) = minutes.filter(|m| *m != 0) {
        parts.push(format!("minutes={m}"));
    }
    if let Some(d) = delay {
        parts.push(format!("delay={d}"));
    }
    if let Some(r) = reason.filter(|r| !r.is_empty()) {
        parts.push(format!("reason={r}"));
    }
    parts.join(" ")
}

fn instance_error(ask: &Ask, messages: &BotMessages) -> BotReply {
    BotReply::text(if ask.raw_instance.is_none() { messages.invalid_input } else { messages.unknown_server })
}

fn label_of(instance: i32, name: Option<&str>) -> String {
    match name {
        Some(n) if !n.trim().is_empty() && n != "-" => n.to_string(),
        _ => instance.to_string(),
    }
}

fn result_text(
    command: BotCommand,
    server: &str,
    minutes: i32,
    result: &BotActionResult,
    messages: &BotMessages,
) -> String {
    match result.outcome {
        BotActionOutcome::Done => match command {
            BotCommand::Postpone => format_template(messages.postponed, &[&messages.format_minutes(minutes)]),
            BotCommand::Resume => messages.resumed.into(),
            BotCommand::Cancel => match result
                .detail
                .strip_prefix("hold=")
                .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_digit()))
            {
                Some(held) => format_template(
                    messages.countdown_cancelled_held,
                    &[&messages.format_minutes(held.parse().unwrap_or(0))],
                ),
                None => messages.countdown_cancelled.into(),
            },
            BotCommand::RestartNow => format_template(messages.done_restart, &[server]),
            BotCommand::Stop => format_template(messages.done_stop, &[server]),
            BotCommand::Start => format_template(messages.done_start, &[server]),
            BotCommand::Update => messages.done_update.into(),
            BotCommand::CheckUpdates => {
                let updates = result.updates.unwrap_or_default();
                let server = if updates.server_update { messages.server_new_version } else { messages.server_current };
                format_template(messages.done_check_updates, &[&updates.outdated_mods.to_string(), server])
            }
            _ => messages.failed.into(),
        },
        BotActionOutcome::NotRunning => messages.not_running.into(),
        BotActionOutcome::AlreadyRunning => messages.already_running.into(),
        BotActionOutcome::NothingPending => {
            if command == BotCommand::Cancel {
                messages.nothing_to_cancel.into()
            } else {
                messages.nothing_pending.into()
            }
        }
        BotActionOutcome::Busy => messages.busy.into(),
        BotActionOutcome::Failed => messages.failed.into(),
    }
}

async fn answer(responder: &dyn BotResponder, reply: BotReply, update: bool) -> Result<(), BotError> {
    if update { responder.update(reply).await } else { responder.reply(reply).await }
}
