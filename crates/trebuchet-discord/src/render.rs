//! Turns the plain answers and status messages into what goes to Discord (port of `BotDiscordRenderer.cs`), still as plain
//! data: the transport only maps it 1:1 to the types of its library and always switches mentions off. Every message stays
//! inside the limits of Discord (a message over a limit would be refused as a whole).

use crate::interaction::{BotQuestion, BotReasonModal, BotReply};
use crate::questions::{BotCustomIdKind, custom_id};
use crate::status_message::{BotButtonStyle, BotStatusMessage};
use crate::util::{UtcTime, cut_utf16, utf16_len};

/// The longest text of a message.
pub const MAX_TEXT_LENGTH: usize = 2000;
/// The most embeds of a message.
pub const MAX_EMBEDS: usize = 10;
/// The most rows of components.
pub const MAX_ROWS: usize = 5;
/// The most buttons in a row.
pub const MAX_BUTTONS_PER_ROW: usize = 5;
const MAX_EMBED_TOTAL: usize = 6000;
const MAX_TITLE: usize = 256;
const MAX_FIELD_NAME: usize = 256;
const MAX_FIELD_VALUE: usize = 1024;
const MAX_FIELDS: usize = 25;
const MAX_FOOTER: usize = 2048;
const MAX_LABEL: usize = 80;
const MAX_PLACEHOLDER: usize = 150;
const MAX_OPTIONS: usize = 25;
const MAX_OPTION_TEXT: usize = 100;
const ANY_INSTANCE: i32 = 1000;
const MAX_MODAL_TITLE: usize = 45;
const MAX_MODAL_LABEL: usize = 45;
const MAX_MODAL_PLACEHOLDER: usize = 100;

/// The ID of the one text field of the reason window (`ReasonFieldId`).
pub const REASON_FIELD_ID: &str = "reason";

/// A field of an embed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedField {
    /// Name (never empty).
    pub name: String,
    /// Value (never empty).
    pub value: String,
    /// Next to the others.
    pub inline: bool,
}

/// An embed (the Discord.Net `Embed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedEmbed {
    /// Title.
    pub title: String,
    /// RGB.
    pub color: u32,
    /// Fields.
    pub fields: Vec<RenderedField>,
    /// Footer text.
    pub footer: Option<String>,
    /// Shown next to the footer.
    pub timestamp: Option<UtcTime>,
}

impl RenderedEmbed {
    /// The length Discord counts against the limit of 6000 (`Embed.Length`).
    pub fn length(&self) -> usize {
        utf16_len(&self.title)
            + self.footer.as_deref().map_or(0, utf16_len)
            + self.fields.iter().map(|f| utf16_len(&f.name) + utf16_len(&f.value)).sum::<usize>()
    }
}

/// The style of a rendered button. Never a link or premium button: those do not come back as a click.
pub type RenderedButtonStyle = BotButtonStyle;

/// A component of a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderedComponent {
    /// A button.
    Button {
        /// Its custom ID.
        custom_id: String,
        /// Its text.
        label: String,
        /// Its colour.
        style: RenderedButtonStyle,
        /// Greyed out.
        disabled: bool,
    },
    /// A menu with one choice.
    Select {
        /// Its custom ID.
        custom_id: String,
        /// Shown while nothing is picked.
        placeholder: Option<String>,
        /// (label, value).
        options: Vec<(String, String)>,
    },
}

/// A message on its way to Discord (port of `BotOutgoingMessage`). Mentions are always off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutgoingMessage {
    /// The text (may be empty when there is an embed or a component).
    pub text: String,
    /// The embeds.
    pub embeds: Vec<RenderedEmbed>,
    /// Rows of components.
    pub rows: Vec<Vec<RenderedComponent>>,
}

/// The reason window (`RenderModal`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedModal {
    /// The title (at most 45).
    pub title: String,
    /// `tb1:rs:<nonce>`.
    pub custom_id: String,
    /// [`REASON_FIELD_ID`].
    pub field_id: String,
    /// The label of the field (at most 45).
    pub label: String,
    /// The placeholder (at most 100).
    pub placeholder: String,
    /// 1 to 4000.
    pub max_length: usize,
}

/// An answer: text, the embeds with their buttons, and the question (if any) at the end (`Render`).
pub fn render_reply(reply: &BotReply) -> OutgoingMessage {
    let (statuses, embeds) = embeds_of(reply.embeds.as_deref().unwrap_or_default());
    let rows = components_of(&statuses, reply.question.as_ref());
    let mut text = cut(&reply.text, MAX_TEXT_LENGTH).to_string();
    // Discord refuses a message without anything in it.
    if text.trim().is_empty() && embeds.is_empty() && rows.is_empty() {
        text = "…".into();
    }
    OutgoingMessage { text, embeds, rows }
}

/// The reason window: one short text field that may stay empty (`RenderModal`).
pub fn render_modal(modal: &BotReasonModal) -> RenderedModal {
    RenderedModal {
        title: cut(&modal.title, MAX_MODAL_TITLE).to_string(),
        custom_id: custom_id::for_reason_modal(&modal.nonce),
        field_id: REASON_FIELD_ID.into(),
        label: cut(&modal.label, MAX_MODAL_LABEL).to_string(),
        placeholder: cut(&modal.placeholder, MAX_MODAL_PLACEHOLDER).to_string(),
        max_length: modal.max_length.clamp(1, 4000),
    }
}

/// The public status message of a server: one embed, its buttons below, no text (`RenderStatus`).
pub fn render_status(message: &BotStatusMessage) -> OutgoingMessage {
    let (statuses, embeds) = embeds_of(std::slice::from_ref(message));
    OutgoingMessage { text: String::new(), embeds, rows: components_of(&statuses, None) }
}

/// A short plain note (`RenderNote`).
pub fn render_note(text: &str) -> OutgoingMessage {
    let clean = cut(text, MAX_TEXT_LENGTH);
    OutgoingMessage {
        text: if clean.trim().is_empty() { "…".into() } else { clean.to_string() },
        embeds: Vec::new(),
        rows: Vec::new(),
    }
}

/// One embed of a status message (`ToEmbed`).
pub fn to_embed(message: &BotStatusMessage) -> RenderedEmbed {
    let mut embed = RenderedEmbed {
        title: cut(&message.title, MAX_TITLE).to_string(),
        color: message.color & 0xFF_FFFF,
        fields: message
            .fields
            .iter()
            .take(MAX_FIELDS)
            .map(|f| RenderedField {
                name: non_empty(cut(&f.name, MAX_FIELD_NAME)),
                value: non_empty(cut(&f.value, MAX_FIELD_VALUE)),
                inline: f.inline,
            })
            .collect(),
        footer: (!message.footer.trim().is_empty()).then(|| cut(&message.footer, MAX_FOOTER).to_string()),
        timestamp: message.updated,
    };
    while embed.length() > MAX_EMBED_TOTAL && !embed.fields.is_empty() {
        embed.fields.pop();
    }
    embed
}

fn embeds_of(messages: &[BotStatusMessage]) -> (Vec<&BotStatusMessage>, Vec<RenderedEmbed>) {
    let mut statuses = Vec::new();
    let mut embeds = Vec::new();
    let mut total = 0;
    for message in messages {
        if embeds.len() >= MAX_EMBEDS {
            break;
        }
        let embed = to_embed(message);
        // The limit of 6000 characters counts all embeds of a message together.
        if total + embed.length() > MAX_EMBED_TOTAL {
            break;
        }
        total += embed.length();
        statuses.push(message);
        embeds.push(embed);
    }
    (statuses, embeds)
}

fn components_of(statuses: &[&BotStatusMessage], question: Option<&BotQuestion>) -> Vec<Vec<RenderedComponent>> {
    let mut rows = Vec::new();
    let question_row = question.and_then(question_row);
    let button_rows = MAX_ROWS - usize::from(question_row.is_some());
    // Several servers in one answer: say on every button which server it is for.
    let with_buttons = statuses.iter().filter(|s| !s.buttons.is_empty()).count();
    for status in statuses {
        let buttons: Vec<RenderedComponent> =
            status.buttons.iter().filter_map(|b| button_of(b, with_buttons > 1)).collect();
        for chunk in buttons.chunks(MAX_BUTTONS_PER_ROW) {
            if rows.len() >= button_rows {
                break;
            }
            rows.push(chunk.to_vec());
        }
    }
    if let Some(row) = question_row {
        rows.push(row);
    }
    rows
}

fn button_of(button: &crate::status_message::BotButton, with_instance: bool) -> Option<RenderedComponent> {
    // Only IDs of the bot itself: anything else would make Discord refuse the whole message.
    let parsed =
        custom_id::parse(Some(&button.custom_id), ANY_INSTANCE).filter(|p| p.kind == BotCustomIdKind::Action)?;
    let label = if with_instance { format!("#{} {}", parsed.instance, button.label) } else { button.label.clone() };
    Some(RenderedComponent::Button {
        custom_id: button.custom_id.clone(),
        label: non_empty(cut(&label, MAX_LABEL)),
        style: button.style,
        disabled: button.disabled,
    })
}

fn question_row(question: &BotQuestion) -> Option<Vec<RenderedComponent>> {
    match question {
        BotQuestion::Confirm { nonce, confirm_label, cancel_label } => {
            let ok = custom_id::for_confirm(nonce);
            let cancel = custom_id::for_cancel(nonce);
            if !is_question_id(&ok) || !is_question_id(&cancel) {
                return None;
            }
            Some(vec![
                RenderedComponent::Button {
                    custom_id: ok,
                    label: non_empty(cut(confirm_label, MAX_LABEL)),
                    style: BotButtonStyle::Danger,
                    disabled: false,
                },
                RenderedComponent::Button {
                    custom_id: cancel,
                    label: non_empty(cut(cancel_label, MAX_LABEL)),
                    style: BotButtonStyle::Secondary,
                    disabled: false,
                },
            ])
        }
        BotQuestion::Select { nonce, placeholder, choices } => {
            let id = custom_id::for_postpone_select(nonce);
            let mut seen = Vec::new();
            let mut options = Vec::new();
            for choice in choices {
                if choice.value.trim().is_empty()
                    || utf16_len(&choice.value) > MAX_OPTION_TEXT
                    || seen.contains(&choice.value)
                {
                    continue;
                }
                seen.push(choice.value.clone());
                if options.len() < MAX_OPTIONS {
                    options.push((non_empty(cut(&choice.label, MAX_OPTION_TEXT)), choice.value.clone()));
                }
            }
            if !is_question_id(&id) || options.is_empty() {
                return None;
            }
            let placeholder = (!placeholder.trim().is_empty()).then(|| cut(placeholder, MAX_PLACEHOLDER).to_string());
            Some(vec![RenderedComponent::Select { custom_id: id, placeholder, options }])
        }
    }
}

fn is_question_id(id: &str) -> bool {
    custom_id::parse(Some(id), ANY_INSTANCE).is_some_and(|p| p.kind != BotCustomIdKind::Action)
}

fn non_empty(text: &str) -> String {
    if text.trim().is_empty() { "-".into() } else { text.to_string() }
}

/// At most `length` characters (UTF-16 units), never ending in half a surrogate pair (`Cut`).
pub fn cut(text: &str, length: usize) -> &str {
    cut_utf16(text, length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::BotChoice;
    use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus, build_status_message};
    use crate::texts::BotTexts;
    use chrono::Utc;

    fn status(instance: i32, state: BotServerState) -> BotStatusMessage {
        let s = BotServerStatus::new(instance, "Server", state, 1, 10, None, BotPendingAction::Restart, None, None);
        build_status_message(&s, &BotTexts::GERMAN, Utc::now())
    }

    #[test]
    fn replies_stay_inside_the_limits() {
        let empty = render_reply(&BotReply::default());
        assert_eq!(empty.text, "…");
        let long = render_reply(&BotReply::text("x".repeat(3000)));
        assert_eq!(long.text.len(), MAX_TEXT_LENGTH);
        let many: Vec<BotStatusMessage> = (0..12).map(|i| status(i, BotServerState::Online)).collect();
        let reply = BotReply {
            text: "Status".into(),
            embeds: Some(many),
            question: Some(BotQuestion::Confirm {
                nonce: "A".repeat(22),
                confirm_label: "OK".into(),
                cancel_label: "".into(),
            }),
        };
        let rendered = render_reply(&reply);
        assert_eq!(rendered.embeds.len(), MAX_EMBEDS);
        assert_eq!(rendered.rows.len(), MAX_ROWS, "four rows of buttons and the question");
        let RenderedComponent::Button { label, .. } = &rendered.rows[0][0] else { panic!("button") };
        assert!(label.starts_with("#0 "), "With several servers every button names its server");
        let RenderedComponent::Button { label, style, .. } = &rendered.rows[4][1] else { panic!("button") };
        assert!(label == "-" && *style == BotButtonStyle::Secondary);
        let single = render_status(&status(3, BotServerState::Online));
        let RenderedComponent::Button { label, .. } = &single.rows[0][0] else { panic!("button") };
        assert!(!label.starts_with('#') && single.text.is_empty());
    }

    #[test]
    fn menus_and_windows() {
        let mut choices: Vec<BotChoice> =
            (0..30).map(|i| BotChoice { label: format!("{i}"), value: format!("{i}") }).collect();
        choices.push(BotChoice { label: "dup".into(), value: "1".into() });
        choices.push(BotChoice { label: "empty".into(), value: " ".into() });
        let reply = BotReply {
            text: "?".into(),
            embeds: None,
            question: Some(BotQuestion::Select { nonce: "B".repeat(22), placeholder: "p".repeat(200), choices }),
        };
        let rendered = render_reply(&reply);
        let RenderedComponent::Select { options, placeholder, custom_id } = &rendered.rows[0][0] else {
            panic!("select")
        };
        assert!(options.len() == 25 && placeholder.as_ref().unwrap().len() == 150 && custom_id.starts_with("tb1:pp:"));
        let bad = BotReply {
            question: Some(BotQuestion::Select { nonce: "bad".into(), placeholder: String::new(), choices: vec![] }),
            ..reply
        };
        assert!(render_reply(&bad).rows.is_empty());
        let modal = render_modal(&BotReasonModal {
            nonce: "C".repeat(22),
            title: "t".repeat(60),
            label: "l".repeat(60),
            placeholder: "p".repeat(200),
            max_length: 0,
        });
        assert!(
            modal.title.len() == 45
                && modal.label.len() == 45
                && modal.placeholder.len() == 100
                && modal.max_length == 1
        );
        assert!(modal.custom_id.starts_with("tb1:rs:") && modal.field_id == "reason");
        assert_eq!(render_note("  ").text, "…");
    }
}
