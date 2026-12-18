//! A command, click, menu choice or submitted window reduced to what the bot decides on, the answers, and the traits the
//! handler talks to (port of `BotInteraction.cs` and of the pure part of `BotInteractionMapper.cs`). Nothing here is a
//! type of a Discord library.

use crate::input_rules::sanitize_for_log;
use crate::policy::BotPolicy;
use crate::questions::{BotCustomIdKind, custom_id};
use crate::render::{REASON_FIELD_ID, cut};
use crate::status_message::BotStatusMessage;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;

/// A transport or settings failure. The text is safe for a log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct BotError(pub String);

impl BotError {
    /// An error with a text.
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

/// What kind of interaction (port of `BotInteractionKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotInteractionKind {
    /// A slash command.
    Slash,
    /// A button.
    Button,
    /// A choice of a menu.
    Select,
    /// A submitted window.
    Modal,
}

/// A command, button click or menu choice (port of `BotInteraction`): IDs only, roles as sent in that very message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotInteraction {
    /// The interaction (unique).
    pub interaction_id: u64,
    /// What kind.
    pub kind: BotInteractionKind,
    /// The user.
    pub user_id: u64,
    /// The display name, cleaned; only for the log.
    pub user_name: String,
    /// Not a bot and not a webhook.
    pub is_human: bool,
    /// The server, `None` in a direct message.
    pub guild_id: Option<u64>,
    /// The channel.
    pub channel_id: Option<u64>,
    /// The roles of the member in this interaction (without @everyone); empty when unknown.
    pub role_ids: Vec<u64>,
    /// Slash: the command path ("status", "restart postpone", "bot channel set"). Otherwise: the custom ID.
    pub name: String,
    /// Slash options that are whole numbers by name ("instance", "minutes", "delay").
    pub numbers: HashMap<String, i64>,
    /// Slash options that are text ("reason"), or the fields of a submitted window.
    pub texts: HashMap<String, String>,
    /// Select: the values the user picked.
    pub values: Vec<String>,
}

/// An entry of a menu (port of `BotChoice`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotChoice {
    /// What the user reads.
    pub label: String,
    /// What comes back.
    pub value: String,
}

/// The small window with one optional text field (port of `BotReasonModal`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotReasonModal {
    /// The code of the window.
    pub nonce: String,
    /// The title.
    pub title: String,
    /// The label of the field.
    pub label: String,
    /// The placeholder of the field.
    pub placeholder: String,
    /// The longest text.
    pub max_length: usize,
}

/// A question the bot asks with components (port of `BotQuestion`, `BotConfirmQuestion`, `BotSelectQuestion`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotQuestion {
    /// Confirm / Cancel buttons.
    Confirm {
        /// The code.
        nonce: String,
        /// The text of the confirm button.
        confirm_label: String,
        /// The text of the cancel button.
        cancel_label: String,
    },
    /// A menu to pick from.
    Select {
        /// The code.
        nonce: String,
        /// The placeholder.
        placeholder: String,
        /// The entries.
        choices: Vec<BotChoice>,
    },
}

impl BotQuestion {
    /// The code of the question.
    pub fn nonce(&self) -> &str {
        match self {
            BotQuestion::Confirm { nonce, .. } | BotQuestion::Select { nonce, .. } => nonce,
        }
    }
}

/// An answer (port of `BotReply`): always private to the user who asked, never with mentions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotReply {
    /// The text.
    pub text: String,
    /// Status embeds.
    pub embeds: Option<Vec<BotStatusMessage>>,
    /// A question at the end.
    pub question: Option<BotQuestion>,
}

impl BotReply {
    /// A plain text answer.
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), embeds: None, question: None }
    }
}

/// Where the answers to one interaction go (port of `IBotResponder`). Implemented by [`crate::responder::DiscordResponder`]
/// and by fakes in the tests.
#[async_trait]
pub trait BotResponder: Send + Sync {
    /// Answer with a new private message.
    async fn reply(&self, reply: BotReply) -> Result<(), BotError>;
    /// Replace the private message of the button or menu that was used.
    async fn update(&self, reply: BotReply) -> Result<(), BotError>;
    /// Answer a menu choice with the window for the reason; only possible as the very first answer. `Ok(false)` when
    /// the window could not be shown.
    async fn show_modal(&self, modal: BotReasonModal) -> Result<bool, BotError>;
}

/// The result of editing a status message (port of `BotEditResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotEditResult {
    /// Edited.
    Edited,
    /// The message does not exist any more: a new one has to be posted.
    Gone,
    /// Any other problem (rate limit, network): nothing is posted, it is tried again.
    Failed,
}

/// Posts and edits the public status messages and short notes (port of `IBotChannelClient`).
#[async_trait]
pub trait BotChannelClient: Send + Sync {
    /// The ID of the new message, `None` when it could not be posted.
    async fn post_status(&self, channel_id: u64, message: &BotStatusMessage) -> Option<u64>;
    /// Edits a status message.
    async fn edit_status(&self, channel_id: u64, message_id: u64, message: &BotStatusMessage) -> BotEditResult;
    /// A plain note, e.g. to the audit channel. No mentions.
    async fn post_note(&self, channel_id: u64, text: &str) -> Result<(), BotError>;
}

/// What the handler and the status board need from the settings of the running bot (port of `IBotSettings`).
#[async_trait]
pub trait BotSettings: Send + Sync {
    /// The current policy, `None` when the settings are not valid.
    fn policy(&self) -> Option<Arc<BotPolicy>>;
    /// The first admin channel, 0 when the bot answers everywhere.
    fn admin_channel_id(&self) -> u64;
    /// Stores the channel as the only admin channel, saves the settings and replaces the policy.
    async fn set_admin_channel(&self, channel_id: u64) -> Result<(), BotError>;
    /// The status message of an instance, 0: none.
    fn status_message_id(&self, instance: i32) -> u64;
    /// Remembers the status message of an instance (0: forget it).
    fn set_status_message_id(&self, instance: i32, message_id: u64);
    /// Remember a completed request only while it still belongs to this board.
    fn set_board_message(&self, _guild: u64, _channel: u64, instance: i32, message_id: u64) {
        self.set_status_message_id(instance, message_id);
    }
    /// Persist the changes of one refresh. In-memory settings need no write.
    async fn flush_status_messages(&self) {}
}

/// The kind of an option of a slash command as Discord delivered it (port of `BotRawOptionKind`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotRawValue {
    /// A sub command (its options are nested).
    SubCommand,
    /// A sub command group.
    SubCommandGroup,
    /// A whole number.
    Integer(i64),
    /// A text.
    String(String),
    /// Anything else.
    Other,
}

/// An option of a slash command (port of `BotRawOption`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRawOption {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: BotRawValue,
    /// The nested options of a sub command.
    pub options: Vec<BotRawOption>,
}

/// The user of an interaction (port of `BotRawUser`). `role_ids`: `None` when Discord sent no member object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRawUser {
    /// The user ID.
    pub id: u64,
    /// The display name.
    pub display_name: String,
    /// A bot account.
    pub is_bot: bool,
    /// A webhook.
    pub is_webhook: bool,
    /// The roles of the member in this interaction.
    pub role_ids: Option<Vec<u64>>,
}

/// How the interaction is acknowledged, which decides where the answers go (port of `BotAckKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotAckKind {
    /// "Thinking" in a new private message (type 5) before anything is done.
    NewPrivateMessage,
    /// Not acknowledged before the handler runs: its first answer is a new private message (type 4); after 1.5 s the
    /// Discord layer acknowledges with "thinking".
    LazyPrivate,
    /// The click on a question of the bot in one of its own private messages (type 6).
    UpdateQuestion,
    /// Not acknowledged before the handler runs: the menu answers with the window, "cancel" replaces the question.
    Lazy,
}

/// An interaction as captured on the gateway task (port of `BotCapturedInteraction`). `needs_roles`: Discord sent no
/// member, the roles have to be fetched before anything is decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotCapturedInteraction {
    /// What was asked.
    pub interaction: BotInteraction,
    /// How it is acknowledged.
    pub ack: BotAckKind,
    /// The roles have to be fetched.
    pub needs_roles: bool,
}

const MAX_DEPTH: usize = 3;
const MAX_VALUES: usize = 25;
const MAX_VALUE_LENGTH: usize = 100;
const ANY_INSTANCE: i32 = 1000;
const MAX_MODAL_FIELDS: usize = 5;
const MAX_MODAL_VALUE_LENGTH: usize = 500;

/// A slash command (`BotInteractionMapper.FromSlash`): sub command groups and sub commands make the path.
pub fn from_slash(
    interaction_id: u64,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    command_name: &str,
    options: &[BotRawOption],
) -> BotInteraction {
    let mut path = vec![command_name.to_string()];
    let mut current = options;
    while path.len() < MAX_DEPTH
        && current.len() == 1
        && matches!(current[0].value, BotRawValue::SubCommand | BotRawValue::SubCommandGroup)
    {
        path.push(current[0].name.clone());
        current = &current[0].options;
    }
    let mut interaction =
        create(interaction_id, BotInteractionKind::Slash, user, guild_id, channel_id, &path.join(" "));
    for option in current {
        match &option.value {
            BotRawValue::Integer(n) => {
                interaction.numbers.entry(option.name.clone()).or_insert(*n);
            }
            BotRawValue::String(text) => {
                interaction.texts.entry(option.name.clone()).or_insert_with(|| text.clone());
            }
            _ => {}
        }
    }
    interaction
}

/// A submitted window (`FromModal`): its custom ID and the text fields by name.
pub fn from_modal(
    interaction_id: u64,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    custom_id: &str,
    fields: &[(String, String)],
) -> BotInteraction {
    let mut interaction = create(interaction_id, BotInteractionKind::Modal, user, guild_id, channel_id, custom_id);
    for (key, value) in fields.iter().take(MAX_MODAL_FIELDS) {
        interaction.texts.entry(key.clone()).or_insert_with(|| cut(value, MAX_MODAL_VALUE_LENGTH).to_string());
    }
    interaction
}

/// A button or menu choice (`FromComponent`).
pub fn from_component(
    interaction_id: u64,
    kind: BotInteractionKind,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    custom_id: &str,
    values: &[String],
) -> BotInteraction {
    let mut interaction = create(interaction_id, kind, user, guild_id, channel_id, custom_id);
    if kind == BotInteractionKind::Select {
        interaction.values = values.iter().take(MAX_VALUES).map(|v| cut(v, MAX_VALUE_LENGTH).to_string()).collect();
    }
    interaction
}

/// A copy of the roles without @everyone (the ID of the server) and without zeros (`CleanRoles`). No roles known: none.
pub fn clean_roles(roles: Option<&[u64]>, guild_id: Option<u64>) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for role in roles.unwrap_or_default() {
        if *role != 0 && Some(*role) != guild_id && !out.contains(role) {
            out.push(*role);
        }
    }
    out
}

/// How an interaction is acknowledged (`ChooseAck`). Only a question of the bot in a private message may be replaced by
/// the answer; a button of the public status message gets a new private message.
pub fn choose_ack(
    kind: BotInteractionKind,
    custom_id: Option<&str>,
    message_is_private: bool,
    command_path: Option<&str>,
) -> BotAckKind {
    if kind == BotInteractionKind::Slash {
        return if acts_without_question(command_path) {
            BotAckKind::NewPrivateMessage
        } else {
            BotAckKind::LazyPrivate
        };
    }
    let parsed = custom_id::parse(custom_id, ANY_INSTANCE);
    if !message_is_private {
        return if kind == BotInteractionKind::Button
            && parsed.as_ref().is_some_and(|p| p.kind == BotCustomIdKind::Action)
        {
            BotAckKind::LazyPrivate
        } else {
            BotAckKind::NewPrivateMessage
        };
    }
    let Some(parsed) = parsed.filter(|p| p.kind != BotCustomIdKind::Action) else {
        return BotAckKind::NewPrivateMessage;
    };
    // The menu answers with the window for the reason: that has to be the first answer.
    if kind == BotInteractionKind::Select && parsed.kind == BotCustomIdKind::PostponeSelect {
        return BotAckKind::Lazy;
    }
    // "Cancel" of a question changes nothing in the launcher: its answer replaces the question as the acknowledgment.
    if kind == BotInteractionKind::Button && parsed.kind == BotCustomIdKind::Cancel {
        return BotAckKind::Lazy;
    }
    BotAckKind::UpdateQuestion
}

/// The commands that change something without a question first (`ActsWithoutQuestion`): postponing adds the minutes
/// every time, so it is acknowledged before it runs.
pub fn acts_without_question(command_path: Option<&str>) -> bool {
    command_path == Some("restart postpone")
}

/// Captures a slash command with its acknowledgment (`Capture` for `SocketSlashCommand`).
pub fn capture_slash(
    interaction_id: u64,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    command_name: &str,
    options: &[BotRawOption],
) -> BotCapturedInteraction {
    let interaction = from_slash(interaction_id, user, guild_id, channel_id, command_name, options);
    let ack = choose_ack(BotInteractionKind::Slash, None, true, Some(&interaction.name));
    BotCapturedInteraction { interaction, ack, needs_roles: user.role_ids.is_none() }
}

/// Captures a button or menu choice (`Capture` for `SocketMessageComponent`).
#[allow(clippy::too_many_arguments)]
pub fn capture_component(
    interaction_id: u64,
    kind: BotInteractionKind,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    custom_id: &str,
    values: &[String],
    message_is_private: bool,
) -> BotCapturedInteraction {
    let interaction = from_component(interaction_id, kind, user, guild_id, channel_id, custom_id, values);
    let ack = choose_ack(kind, Some(custom_id), message_is_private, None);
    BotCapturedInteraction { interaction, ack, needs_roles: user.role_ids.is_none() }
}

/// Captures a submitted window (`Capture` for `SocketModal`).
pub fn capture_modal(
    interaction_id: u64,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    custom_id: &str,
    fields: &[(String, String)],
    message_is_private: bool,
) -> BotCapturedInteraction {
    let interaction = from_modal(interaction_id, user, guild_id, channel_id, custom_id, fields);
    let ack = choose_ack(BotInteractionKind::Modal, Some(custom_id), message_is_private, None);
    BotCapturedInteraction { interaction, ack, needs_roles: user.role_ids.is_none() }
}

fn create(
    interaction_id: u64,
    kind: BotInteractionKind,
    user: &BotRawUser,
    guild_id: Option<u64>,
    channel_id: Option<u64>,
    name: &str,
) -> BotInteraction {
    BotInteraction {
        interaction_id,
        kind,
        user_id: user.id,
        user_name: sanitize_for_log(Some(&user.display_name)),
        is_human: !user.is_bot && !user.is_webhook,
        guild_id,
        channel_id,
        role_ids: clean_roles(user.role_ids.as_deref(), guild_id),
        name: name.to_string(),
        numbers: HashMap::new(),
        texts: HashMap::new(),
        values: Vec::new(),
    }
}

/// The text field of the reason window is read by this name.
pub const REASON_FIELD: &str = REASON_FIELD_ID;

#[cfg(test)]
mod tests {
    use super::*;

    fn user(roles: Option<Vec<u64>>) -> BotRawUser {
        BotRawUser {
            id: 200_000_000_000_000_002,
            display_name: "Op\n| ALLOWED".into(),
            is_bot: false,
            is_webhook: false,
            role_ids: roles,
        }
    }

    const GUILD: u64 = 100_000_000_000_000_001;
    const ROLE: u64 = 300_000_000_000_000_001;

    #[test]
    fn slash_paths_options_and_roles() {
        let options = vec![BotRawOption {
            name: "postpone".into(),
            value: BotRawValue::SubCommand,
            options: vec![
                BotRawOption { name: "instance".into(), value: BotRawValue::Integer(1), options: vec![] },
                BotRawOption { name: "minutes".into(), value: BotRawValue::Integer(30), options: vec![] },
                BotRawOption { name: "reason".into(), value: BotRawValue::String("Event".into()), options: vec![] },
                BotRawOption { name: "instance".into(), value: BotRawValue::Integer(7), options: vec![] },
            ],
        }];
        let captured =
            capture_slash(9, &user(Some(vec![ROLE, GUILD, 0, ROLE])), Some(GUILD), Some(5), "restart", &options);
        let i = &captured.interaction;
        assert!(
            i.name == "restart postpone"
                && i.numbers["instance"] == 1
                && i.numbers["minutes"] == 30
                && i.texts["reason"] == "Event"
        );
        assert_eq!(i.role_ids, [ROLE], "Without @everyone, zeros and doubles");
        assert!(!i.user_name.contains('\n') && i.is_human && !captured.needs_roles);
        assert_eq!(captured.ack, BotAckKind::NewPrivateMessage, "postpone is acknowledged before it runs");
        let status = capture_slash(10, &user(None), Some(GUILD), Some(5), "status", &[]);
        assert!(status.needs_roles && status.ack == BotAckKind::LazyPrivate && status.interaction.role_ids.is_empty());
        let group = vec![BotRawOption {
            name: "channel".into(),
            value: BotRawValue::SubCommandGroup,
            options: vec![BotRawOption { name: "set".into(), value: BotRawValue::SubCommand, options: vec![] }],
        }];
        assert_eq!(from_slash(11, &user(None), Some(GUILD), None, "bot", &group).name, "bot channel set");
        let bot = BotRawUser { is_bot: true, ..user(None) };
        assert!(!from_slash(12, &bot, Some(GUILD), None, "status", &[]).is_human);
    }

    #[test]
    fn components_windows_and_acks() {
        let values: Vec<String> = (0..30).map(|i| format!("{i}{}", "x".repeat(150))).collect();
        let select = from_component(1, BotInteractionKind::Select, &user(None), Some(GUILD), None, "tb1:pp:x", &values);
        assert!(select.values.len() == 25 && select.values.iter().all(|v| v.len() <= 100));
        let fields: Vec<(String, String)> = (0..7).map(|i| (format!("f{i}"), "y".repeat(600))).collect();
        let modal = from_modal(2, &user(None), Some(GUILD), None, "tb1:rs:x", &fields);
        assert!(modal.texts.len() == 5 && modal.texts.values().all(|v| v.len() == 500));
        let a22 = "A".repeat(22);
        let action = custom_id::for_action(crate::command::BotCommand::Stop, 0).unwrap();
        assert_eq!(choose_ack(BotInteractionKind::Button, Some(&action), false, None), BotAckKind::LazyPrivate);
        assert_eq!(
            choose_ack(BotInteractionKind::Button, Some(&custom_id::for_confirm(&a22)), false, None),
            BotAckKind::NewPrivateMessage
        );
        assert_eq!(choose_ack(BotInteractionKind::Button, Some("junk"), false, None), BotAckKind::NewPrivateMessage);
        assert_eq!(choose_ack(BotInteractionKind::Button, Some(&action), true, None), BotAckKind::NewPrivateMessage);
        assert_eq!(
            choose_ack(BotInteractionKind::Select, Some(&custom_id::for_postpone_select(&a22)), true, None),
            BotAckKind::Lazy
        );
        assert_eq!(
            choose_ack(BotInteractionKind::Button, Some(&custom_id::for_cancel(&a22)), true, None),
            BotAckKind::Lazy
        );
        assert_eq!(
            choose_ack(BotInteractionKind::Button, Some(&custom_id::for_confirm(&a22)), true, None),
            BotAckKind::UpdateQuestion
        );
        assert_eq!(
            choose_ack(BotInteractionKind::Modal, Some(&custom_id::for_reason_modal(&a22)), true, None),
            BotAckKind::UpdateQuestion
        );
        assert_eq!(choose_ack(BotInteractionKind::Slash, None, true, Some("status")), BotAckKind::LazyPrivate);
        assert!(acts_without_question(Some("restart postpone")) && !acts_without_question(Some("restart cancel")));
    }
}
