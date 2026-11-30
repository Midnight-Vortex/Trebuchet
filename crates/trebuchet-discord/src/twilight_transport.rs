//! The real Discord transport with twilight 0.18 (replaces the Discord.Net parts of the C# bot: `DiscordBotService`'s
//! client, `SocketChannelTransport`, `SocketInteractionTransport`, `DiscordNetAccountClient`,
//! `DiscordNetCommandRegistrar.RegisterAsync`, `BotInteractionMapper.Capture`, `BotSecurityChecks.SnapshotOf`). One shard
//! with the Guilds intent only (no privileged intent), HTTP with mentions switched off by default, an in-memory cache of
//! guilds, channels, roles and the bot's own member. Compiled, but not run in this environment (no Discord).

use crate::channel::ChannelTransport;
use crate::command_registry::{CommandDefinition, CommandOptionDefinition, CommandOptionKind};
use crate::discord_log::describe_error;
use crate::identity::{BotAccountClient, BotAvatarImage};
use crate::interaction::{
    BotCapturedInteraction, BotError, BotInteractionKind, BotRawOption, BotRawUser, BotRawValue, capture_component,
    capture_modal, capture_slash,
};
use crate::render::{OutgoingMessage, RenderedComponent, RenderedEmbed, RenderedModal};
use crate::responder::InteractionTransport;
use crate::security::{BotChannelAccess, BotGuildSnapshot};
use crate::status_message::BotButtonStyle;
use crate::transport::{
    DiscordConnector, DiscordSession, GatewayEvent, IncomingInteraction, LibraryLogLevel, LoginFailure,
};
use async_trait::async_trait;
use base64::Engine;
use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use twilight_cache_inmemory::{DefaultInMemoryCache, ResourceType};
use twilight_gateway::{CloseFrame, Config, Event, EventTypeFlags, Intents, MessageSender, Shard, ShardId, StreamExt};
use twilight_http::Client;
use twilight_http::api_error::ApiError;
use twilight_http::error::ErrorType;
use twilight_model::application::command::{
    Command, CommandOption, CommandOptionType, CommandOptionValue, CommandType,
};
use twilight_model::application::interaction::application_command::{
    CommandDataOption, CommandOptionValue as DataValue,
};
use twilight_model::application::interaction::modal::ModalInteractionComponent;
use twilight_model::application::interaction::{Interaction, InteractionContextType, InteractionData};
use twilight_model::channel::message::component::{
    ActionRow, Button, ButtonStyle, Component, ComponentType, Label, SelectMenu, SelectMenuOption, SelectMenuType,
    TextInput, TextInputStyle,
};
use twilight_model::channel::message::embed::{EmbedField, EmbedFooter};
use twilight_model::channel::message::{AllowedMentions, Embed, MessageFlags};
use twilight_model::gateway::payload::incoming::GuildCreate;
use twilight_model::guild::Permissions;
use twilight_model::http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType};
use twilight_model::id::Id;
use twilight_model::id::marker::{ApplicationMarker, ChannelMarker, GuildMarker, UserMarker};
use twilight_model::oauth::ApplicationIntegrationType;
use twilight_model::util::Timestamp;

/// How long a ready waits for the servers it names before it is reported anyway (Discord.Net waits for them too).
const GUILD_DOWNLOAD_LIMIT: Duration = Duration::from_secs(15);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);

fn error_text(error: &twilight_http::Error) -> String {
    describe_error(error)
}

fn bot_error(error: twilight_http::Error) -> BotError {
    BotError::new(error_text(&error))
}

fn is_not_found(error: &twilight_http::Error) -> bool {
    match error.kind() {
        ErrorType::Response { status, error, .. } => {
            status.get() == 404 || matches!(error, ApiError::General(general) if general.code == 10008)
        }
        _ => false,
    }
}

fn status_of(error: &twilight_http::Error) -> Option<u16> {
    match error.kind() {
        ErrorType::Response { status, .. } => Some(status.get()),
        _ => None,
    }
}

/// The classification of a failed login (`ClassifyLoginFailure`).
fn classify(error: twilight_http::Error) -> LoginFailure {
    let text = error_text(&error);
    match error.kind() {
        ErrorType::Unauthorized => LoginFailure::Rejected(text),
        ErrorType::Response { status, .. } if matches!(status.get(), 401 | 403) => LoginFailure::Rejected(text),
        ErrorType::Response { .. }
        | ErrorType::RequestError
        | ErrorType::RequestTimedOut
        | ErrorType::RequestCanceled => LoginFailure::Unreachable(text),
        _ => LoginFailure::Other(text),
    }
}

/// Logs in with twilight (port of the login of `DiscordBotService`).
#[derive(Debug, Default, Clone, Copy)]
pub struct TwilightConnector;

#[async_trait]
impl DiscordConnector for TwilightConnector {
    async fn login(&self, token: &str) -> Result<Arc<dyn DiscordSession>, LoginFailure> {
        let http = Arc::new(
            Client::builder()
                .token(token.to_string())
                .default_allowed_mentions(AllowedMentions::default())
                .timeout(HTTP_TIMEOUT)
                .build(),
        );
        let user = http
            .current_user()
            .await
            .map_err(classify)?
            .model()
            .await
            .map_err(|e| LoginFailure::Other(describe_error(&e)))?;
        let application = http
            .current_user_application()
            .await
            .map_err(classify)?
            .model()
            .await
            .map_err(|e| LoginFailure::Other(describe_error(&e)))?;
        let cache = DefaultInMemoryCache::builder()
            .resource_types(
                ResourceType::GUILD
                    | ResourceType::CHANNEL
                    | ResourceType::ROLE
                    | ResourceType::MEMBER
                    | ResourceType::USER_CURRENT,
            )
            .build();
        Ok(Arc::new(TwilightSession {
            http,
            token: token.to_string(),
            application_id: application.id,
            user_id: AtomicU64::new(user.id.get()),
            user_name: Mutex::new(Some(user.name)),
            cache: Arc::new(cache),
            latency: Arc::new(AtomicI32::new(-1)),
            shard: Mutex::new(None),
        }))
    }
}

struct ShardRun {
    task: JoinHandle<()>,
    sender: MessageSender,
    cancel: CancellationToken,
}

/// One logged in connection.
pub struct TwilightSession {
    http: Arc<Client>,
    token: String,
    application_id: Id<ApplicationMarker>,
    user_id: AtomicU64,
    user_name: Mutex<Option<String>>,
    cache: Arc<DefaultInMemoryCache>,
    latency: Arc<AtomicI32>,
    shard: Mutex<Option<ShardRun>>,
}

fn guild(id: u64) -> Result<Id<GuildMarker>, BotError> {
    Id::new_checked(id).ok_or_else(|| BotError::new("not an ID"))
}

fn channel(id: u64) -> Result<Id<ChannelMarker>, BotError> {
    Id::new_checked(id).ok_or_else(|| BotError::new("not an ID"))
}

fn user(id: u64) -> Result<Id<UserMarker>, BotError> {
    Id::new_checked(id).ok_or_else(|| BotError::new("not an ID"))
}

struct EventContext {
    http: Arc<Client>,
    application_id: Id<ApplicationMarker>,
    cache: Arc<DefaultInMemoryCache>,
    latency: Arc<AtomicI32>,
    events: mpsc::UnboundedSender<GatewayEvent>,
}

impl EventContext {
    fn send(&self, event: GatewayEvent) {
        let _ = self.events.send(event);
    }
}

async fn run_shard(mut shard: Shard, context: EventContext, cancel: CancellationToken) {
    // The servers a ready names that are not available yet; the ready is reported once all are there.
    let mut waiting: Option<(HashSet<u64>, Vec<u64>, tokio::time::Instant)> = None;
    // The servers the bot is on, so that a server coming back after an outage is not reported as joined.
    let mut known: HashSet<u64> = HashSet::new();
    loop {
        let deadline = waiting.as_ref().map(|w| w.2);
        let next = tokio::select! {
            next = shard.next_event(EventTypeFlags::all()) => next,
            () = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some((_, all, _)) = waiting.take() {
                    context.send(GatewayEvent::Ready { guild_ids: all });
                }
                continue;
            }
            () = cancel.cancelled() => break,
        };
        let event = match next {
            Some(Ok(event)) => event,
            Some(Err(error)) => {
                context
                    .send(GatewayEvent::Log(LibraryLogLevel::Warning, format!("Gateway: {}", describe_error(&error))));
                continue;
            }
            None => {
                context.send(GatewayEvent::Disconnected("the gateway closed".into()));
                break;
            }
        };
        context.cache.update(&event);
        match event {
            Event::Ready(ready) => {
                let all: Vec<u64> = ready.guilds.iter().map(|g| g.id.get()).collect();
                known = all.iter().copied().collect();
                context.send(GatewayEvent::Connected);
                if all.is_empty() {
                    context.send(GatewayEvent::Ready { guild_ids: all });
                } else {
                    waiting =
                        Some((all.iter().copied().collect(), all, tokio::time::Instant::now() + GUILD_DOWNLOAD_LIMIT));
                }
            }
            Event::GuildCreate(created) => {
                let id = created.id().get();
                let was_waiting = waiting.as_mut().is_some_and(|(pending, _, _)| pending.remove(&id));
                if was_waiting {
                    if waiting.as_ref().is_some_and(|(pending, _, _)| pending.is_empty())
                        && let Some((_, all, _)) = waiting.take()
                    {
                        context.send(GatewayEvent::Ready { guild_ids: all });
                    }
                } else if known.insert(id) && matches!(*created, GuildCreate::Available(_)) {
                    // A server that comes back after an outage is no new server (Discord.Net: GuildAvailable, not
                    // JoinedGuild).
                    let name = context.cache.guild(created.id()).map(|g| g.name().to_string()).unwrap_or_default();
                    context.send(GatewayEvent::JoinedGuild { id, name });
                }
            }
            Event::GuildDelete(deleted) if deleted.unavailable != Some(true) => {
                known.remove(&deleted.id.get());
                context.send(GatewayEvent::LeftGuild { id: deleted.id.get() });
            }
            Event::Resumed => context.send(GatewayEvent::Connected),
            Event::GatewayClose(frame) => {
                let reason = frame.map_or_else(|| "closed".to_string(), |f| format!("close code {}", f.code));
                context.send(GatewayEvent::Disconnected(reason));
            }
            Event::GatewayHeartbeatAck => {
                if let Some(average) = shard.latency().average() {
                    let ms = average.as_millis().min(i32::MAX as u128) as i32;
                    if context.latency.swap(ms, Ordering::SeqCst) != ms {
                        context.send(GatewayEvent::Latency(ms));
                    }
                }
            }
            Event::InteractionCreate(interaction) => {
                let interaction = interaction.0;
                if let Some(captured) = capture(&interaction) {
                    let transport = Arc::new(TwilightInteraction {
                        http: context.http.clone(),
                        application_id: context.application_id,
                        interaction_id: interaction.id,
                        token: interaction.token.clone(),
                        is_component: matches!(interaction.data, Some(InteractionData::MessageComponent(_))),
                    });
                    context.send(GatewayEvent::Interaction(Box::new(IncomingInteraction { captured, transport })));
                }
            }
            _ => {}
        }
    }
}

/// Reduces an interaction to what the bot decides on, on the gateway task (`BotInteractionMapper.Capture`).
fn capture(interaction: &Interaction) -> Option<BotCapturedInteraction> {
    let member_user = interaction.member.as_ref().and_then(|m| m.user.as_ref());
    let account = member_user.or(interaction.user.as_ref())?;
    let display = interaction
        .member
        .as_ref()
        .and_then(|m| m.nick.clone())
        .or_else(|| account.global_name.clone())
        .unwrap_or_else(|| account.name.clone());
    let raw = BotRawUser {
        id: account.id.get(),
        display_name: display,
        is_bot: account.bot,
        is_webhook: false,
        role_ids: interaction.member.as_ref().map(|m| m.roles.iter().map(|r| r.get()).collect()),
    };
    let guild_id = interaction.guild_id.map(|g| g.get());
    #[allow(deprecated)]
    let channel_id = interaction.channel.as_ref().map(|c| c.id.get()).or(interaction.channel_id.map(|c| c.get()));
    let private =
        interaction.message.as_ref().and_then(|m| m.flags).is_some_and(|f| f.contains(MessageFlags::EPHEMERAL));
    let id = interaction.id.get();
    match interaction.data.as_ref()? {
        InteractionData::ApplicationCommand(data) => {
            let options: Vec<BotRawOption> = data.options.iter().map(option_of).collect();
            Some(capture_slash(id, &raw, guild_id, channel_id, &data.name, &options))
        }
        InteractionData::MessageComponent(data) => {
            let kind = if data.component_type == ComponentType::Button {
                BotInteractionKind::Button
            } else {
                BotInteractionKind::Select
            };
            Some(capture_component(id, kind, &raw, guild_id, channel_id, &data.custom_id, &data.values, private))
        }
        InteractionData::ModalSubmit(data) => {
            let mut fields = Vec::new();
            for component in &data.components {
                collect_text_inputs(component, &mut fields);
            }
            Some(capture_modal(id, &raw, guild_id, channel_id, &data.custom_id, &fields, private))
        }
        _ => None,
    }
}

fn collect_text_inputs(component: &ModalInteractionComponent, out: &mut Vec<(String, String)>) {
    match component {
        ModalInteractionComponent::TextInput(input) if !input.custom_id.is_empty() => {
            out.push((input.custom_id.clone(), input.value.clone()))
        }
        ModalInteractionComponent::Label(label) => collect_text_inputs(&label.component, out),
        ModalInteractionComponent::ActionRow(row) => row.components.iter().for_each(|c| collect_text_inputs(c, out)),
        _ => {}
    }
}

fn option_of(option: &CommandDataOption) -> BotRawOption {
    let (value, options) = match &option.value {
        DataValue::SubCommand(inner) => (BotRawValue::SubCommand, inner.iter().map(option_of).collect()),
        DataValue::SubCommandGroup(inner) => (BotRawValue::SubCommandGroup, inner.iter().map(option_of).collect()),
        DataValue::Integer(n) => (BotRawValue::Integer(*n), Vec::new()),
        DataValue::String(s) => (BotRawValue::String(s.clone()), Vec::new()),
        _ => (BotRawValue::Other, Vec::new()),
    };
    BotRawOption { name: option.name.clone(), value, options }
}

fn embed_of(embed: &RenderedEmbed) -> Embed {
    Embed {
        author: None,
        color: Some(embed.color),
        description: None,
        fields: embed
            .fields
            .iter()
            .map(|f| EmbedField { inline: f.inline, name: f.name.clone(), value: f.value.clone() })
            .collect(),
        flags: None,
        footer: embed.footer.as_ref().map(|text| EmbedFooter {
            icon_url: None,
            proxy_icon_url: None,
            text: text.clone(),
        }),
        image: None,
        kind: "rich".into(),
        provider: None,
        thumbnail: None,
        timestamp: embed.timestamp.and_then(|t| Timestamp::from_secs(t.timestamp()).ok()),
        title: Some(embed.title.clone()),
        url: None,
        video: None,
    }
}

fn style_of(style: BotButtonStyle) -> ButtonStyle {
    match style {
        BotButtonStyle::Success => ButtonStyle::Success,
        BotButtonStyle::Danger => ButtonStyle::Danger,
        BotButtonStyle::Primary => ButtonStyle::Primary,
        // Never a link or premium button: those do not come back to the bot as a click.
        BotButtonStyle::Secondary => ButtonStyle::Secondary,
    }
}

fn component_of(component: &RenderedComponent) -> Component {
    match component {
        RenderedComponent::Button { custom_id, label, style, disabled } => Component::Button(Button {
            custom_id: Some(custom_id.clone()),
            disabled: *disabled,
            emoji: None,
            id: None,
            label: Some(label.clone()),
            sku_id: None,
            style: style_of(*style),
            url: None,
        }),
        RenderedComponent::Select { custom_id, placeholder, options } => Component::SelectMenu(SelectMenu {
            channel_types: None,
            custom_id: custom_id.clone(),
            default_values: None,
            disabled: false,
            id: None,
            kind: SelectMenuType::Text,
            max_values: Some(1),
            min_values: Some(1),
            options: Some(
                options
                    .iter()
                    .map(|(label, value)| SelectMenuOption {
                        default: false,
                        description: None,
                        emoji: None,
                        label: label.clone(),
                        value: value.clone(),
                    })
                    .collect(),
            ),
            placeholder: placeholder.clone(),
            required: None,
        }),
    }
}

fn rows_of(message: &OutgoingMessage) -> Vec<Component> {
    message
        .rows
        .iter()
        .map(|row| Component::ActionRow(ActionRow { components: row.iter().map(component_of).collect(), id: None }))
        .collect()
}

fn embeds_of(message: &OutgoingMessage) -> Vec<Embed> {
    message.embeds.iter().map(embed_of).collect()
}

fn response_data(message: &OutgoingMessage, ephemeral: bool) -> InteractionResponseData {
    InteractionResponseData {
        allowed_mentions: Some(AllowedMentions::default()),
        components: Some(rows_of(message)),
        content: Some(message.text.clone()),
        embeds: Some(embeds_of(message)),
        flags: ephemeral.then_some(MessageFlags::EPHEMERAL),
        ..InteractionResponseData::default()
    }
}

#[allow(deprecated)]
fn modal_data(modal: &RenderedModal) -> InteractionResponseData {
    let input = TextInput {
        custom_id: modal.field_id.clone(),
        id: None,
        label: None,
        max_length: Some(modal.max_length.min(4000) as u16),
        min_length: Some(0),
        placeholder: Some(modal.placeholder.clone()),
        required: Some(false),
        style: TextInputStyle::Short,
        value: None,
    };
    InteractionResponseData {
        custom_id: Some(modal.custom_id.clone()),
        title: Some(modal.title.clone()),
        components: Some(vec![Component::Label(Label {
            component: Box::new(Component::TextInput(input)),
            description: None,
            id: None,
            label: modal.label.clone(),
        })]),
        ..InteractionResponseData::default()
    }
}

/// Answers one interaction (port of `SocketInteractionTransport`).
struct TwilightInteraction {
    http: Arc<Client>,
    application_id: Id<ApplicationMarker>,
    interaction_id: Id<twilight_model::id::marker::InteractionMarker>,
    token: String,
    is_component: bool,
}

impl TwilightInteraction {
    async fn respond(
        &self,
        kind: InteractionResponseType,
        data: Option<InteractionResponseData>,
    ) -> Result<(), BotError> {
        let response = InteractionResponse { kind, data };
        self.http
            .interaction(self.application_id)
            .create_response(self.interaction_id, &self.token, &response)
            .await
            .map(|_| ())
            .map_err(bot_error)
    }
}

#[async_trait]
impl InteractionTransport for TwilightInteraction {
    async fn modify_original(&self, message: &OutgoingMessage) -> Result<(), BotError> {
        let (embeds, rows) = (embeds_of(message), rows_of(message));
        let content = (!message.text.is_empty()).then_some(message.text.as_str());
        self.http
            .interaction(self.application_id)
            .update_response(&self.token)
            .content(content)
            .embeds(Some(&embeds))
            // Empty components remove the old buttons or menu.
            .components(Some(&rows))
            .allowed_mentions(Some(&AllowedMentions::default()))
            .await
            .map(|_| ())
            .map_err(bot_error)
    }

    async fn followup(&self, message: &OutgoingMessage) -> Result<(), BotError> {
        let (embeds, rows) = (embeds_of(message), rows_of(message));
        let mentions = AllowedMentions::default();
        let interaction = self.http.interaction(self.application_id);
        let mut request = interaction
            .create_followup(&self.token)
            .embeds(&embeds)
            .components(&rows)
            .flags(MessageFlags::EPHEMERAL)
            .allowed_mentions(Some(&mentions));
        if !message.text.is_empty() {
            request = request.content(&message.text);
        }
        request.await.map(|_| ()).map_err(bot_error)
    }

    async fn delete_original(&self) -> Result<(), BotError> {
        self.http.interaction(self.application_id).delete_response(&self.token).await.map(|_| ()).map_err(bot_error)
    }

    async fn respond_modal(&self, modal: &RenderedModal) -> Result<(), BotError> {
        if !self.is_component {
            return Err(BotError::new("Only a menu choice or a click can open the window"));
        }
        self.respond(InteractionResponseType::Modal, Some(modal_data(modal))).await
    }

    async fn respond_update(&self, message: &OutgoingMessage) -> Result<(), BotError> {
        if !self.is_component {
            return Err(BotError::new("Only a menu choice or a click can update its message"));
        }
        self.respond(InteractionResponseType::UpdateMessage, Some(response_data(message, false))).await
    }

    async fn respond_new(&self, message: &OutgoingMessage) -> Result<(), BotError> {
        self.respond(InteractionResponseType::ChannelMessageWithSource, Some(response_data(message, true))).await
    }

    async fn defer_update(&self) -> Result<(), BotError> {
        if self.is_component {
            self.respond(InteractionResponseType::DeferredUpdateMessage, None).await
        } else {
            self.defer_new().await
        }
    }

    async fn defer_new(&self) -> Result<(), BotError> {
        let data =
            InteractionResponseData { flags: Some(MessageFlags::EPHEMERAL), ..InteractionResponseData::default() };
        self.respond(InteractionResponseType::DeferredChannelMessageWithSource, Some(data)).await
    }
}

fn option_definition(option: &CommandOptionDefinition) -> CommandOption {
    let (kind, min, max, max_length) = match option.kind {
        CommandOptionKind::SubCommand => (CommandOptionType::SubCommand, None, None, None),
        CommandOptionKind::SubCommandGroup => (CommandOptionType::SubCommandGroup, None, None, None),
        CommandOptionKind::Integer { min, max } => (
            CommandOptionType::Integer,
            min.map(CommandOptionValue::Integer),
            max.map(CommandOptionValue::Integer),
            None,
        ),
        CommandOptionKind::String { max_length } => (CommandOptionType::String, None, None, Some(max_length as u16)),
    };
    let nested = matches!(option.kind, CommandOptionKind::SubCommand | CommandOptionKind::SubCommandGroup);
    CommandOption {
        autocomplete: None,
        channel_types: None,
        choices: None,
        description: option.description.clone(),
        description_localizations: None,
        kind,
        max_length,
        max_value: max,
        min_length: None,
        min_value: min,
        name: option.name.clone(),
        name_localizations: None,
        options: nested.then(|| option.options.iter().map(option_definition).collect()),
        file_types: None,
        required: (!nested).then_some(option.required),
    }
}

#[allow(deprecated)]
fn command_of(definition: &CommandDefinition, guild_id: Id<GuildMarker>, with_contexts: bool) -> Command {
    Command {
        application_id: None,
        contexts: with_contexts.then(|| vec![InteractionContextType::Guild]),
        default_member_permissions: None,
        description: definition.description.clone(),
        description_localizations: None,
        dm_permission: with_contexts.then_some(false),
        guild_id: Some(guild_id),
        id: None,
        integration_types: with_contexts.then(|| vec![ApplicationIntegrationType::GuildInstall]),
        kind: CommandType::ChatInput,
        name: definition.name.clone(),
        name_localizations: None,
        nsfw: Some(false),
        options: definition.options.iter().map(option_definition).collect(),
        version: Id::new(1),
    }
}

impl TwilightSession {
    fn current_user_id(&self) -> Option<Id<UserMarker>> {
        Id::new_checked(self.user_id.load(Ordering::SeqCst))
    }
}

#[async_trait]
impl ChannelTransport for TwilightSession {
    fn guild_of(&self, channel_id: u64) -> Result<Option<u64>, BotError> {
        let id = channel(channel_id)?;
        Ok(self.cache.channel(id).and_then(|c| c.guild_id).map(|g| g.get()))
    }

    async fn send(&self, channel_id: u64, message: &OutgoingMessage) -> Result<u64, BotError> {
        let (embeds, rows) = (embeds_of(message), rows_of(message));
        let mentions = AllowedMentions::default();
        let mut request = self
            .http
            .create_message(channel(channel_id)?)
            .embeds(&embeds)
            .components(&rows)
            .allowed_mentions(Some(&mentions));
        if !message.text.is_empty() {
            request = request.content(&message.text);
        }
        let sent = request.await.map_err(bot_error)?.model().await.map_err(|e| BotError::new(describe_error(&e)))?;
        Ok(sent.id.get())
    }

    async fn modify(&self, channel_id: u64, message_id: u64, message: &OutgoingMessage) -> Result<bool, BotError> {
        let (embeds, rows) = (embeds_of(message), rows_of(message));
        let content = (!message.text.is_empty()).then_some(message.text.as_str());
        let message_id = Id::new_checked(message_id).ok_or_else(|| BotError::new("not an ID"))?;
        let result = self
            .http
            .update_message(channel(channel_id)?, message_id)
            .content(content)
            .embeds(Some(&embeds))
            .components(Some(&rows))
            .allowed_mentions(Some(&AllowedMentions::default()))
            .await;
        match result {
            Ok(_) => Ok(true),
            Err(error) if is_not_found(&error) => Ok(false),
            Err(error) => Err(bot_error(error)),
        }
    }
}

#[async_trait]
impl BotAccountClient for TwilightSession {
    fn user_id(&self) -> u64 {
        self.user_id.load(Ordering::SeqCst)
    }

    fn username(&self) -> Option<String> {
        self.user_name.lock().ok().and_then(|n| n.clone())
    }

    async fn set_username(&self, name: &str, _: &CancellationToken) -> Result<(), BotError> {
        let user = self.http.update_current_user().username(name).await.map_err(bot_error)?;
        let model = user.model().await.map_err(|e| BotError::new(describe_error(&e)))?;
        if let Ok(mut current) = self.user_name.lock() {
            *current = Some(model.name);
        }
        Ok(())
    }

    async fn set_avatar(&self, image: &BotAvatarImage, _: &CancellationToken) -> Result<(), BotError> {
        let data = format!(
            "data:{};base64,{}",
            image.content_type,
            base64::engine::general_purpose::STANDARD.encode(&image.bytes)
        );
        self.http.update_current_user().avatar(Some(&data)).await.map(|_| ()).map_err(bot_error)
    }
}

#[async_trait]
impl DiscordSession for TwilightSession {
    async fn start(&self) -> Result<mpsc::UnboundedReceiver<GatewayEvent>, BotError> {
        let (events, receiver) = mpsc::unbounded_channel();
        // Slash commands, buttons and menus need nothing else: no members, presences or message content.
        let config = Config::new(self.token.clone(), Intents::GUILDS);
        let shard = Shard::with_config(ShardId::ONE, config);
        let sender = shard.sender();
        let cancel = CancellationToken::new();
        let context = EventContext {
            http: self.http.clone(),
            application_id: self.application_id,
            cache: self.cache.clone(),
            latency: self.latency.clone(),
            events,
        };
        let task = tokio::spawn(run_shard(shard, context, cancel.clone()));
        if let Ok(mut slot) = self.shard.lock() {
            *slot = Some(ShardRun { task, sender, cancel });
        }
        Ok(receiver)
    }

    async fn stop(&self) {
        let run = self.shard.lock().ok().and_then(|mut s| s.take());
        if let Some(run) = run {
            let _ = run.sender.close(CloseFrame::NORMAL);
            tokio::time::sleep(Duration::from_millis(200)).await;
            run.cancel.cancel();
            if tokio::time::timeout(Duration::from_secs(5), run.task).await.is_err() {
                tracing::debug!("Discord bot: the gateway task did not end in time");
            }
        }
    }

    fn guild_name(&self, guild_id: u64) -> Option<String> {
        let id = guild(guild_id).ok()?;
        self.cache.guild(id).map(|g| g.name().to_string())
    }

    fn bot_name(&self) -> Option<String> {
        self.username()
    }

    fn latency_ms(&self) -> i32 {
        self.latency.load(Ordering::SeqCst)
    }

    async fn leave_guild(&self, guild_id: u64) -> Result<(), BotError> {
        self.http.leave_guild(guild(guild_id)?).await.map(|_| ()).map_err(bot_error)
    }

    async fn register_commands(&self, guild_id: u64, commands: &[CommandDefinition]) -> Result<(), BotError> {
        let id = guild(guild_id)?;
        let interaction = self.http.interaction(self.application_id);
        let flagged: Vec<Command> = commands.iter().map(|c| command_of(c, id, true)).collect();
        if let Err(error) = interaction.set_guild_commands(id, &flagged).await {
            if status_of(&error) != Some(400) {
                return Err(bot_error(error));
            }
            // Discord documents the context flags for global commands only: registered without them rather than not at all.
            tracing::warn!(
                "Discord bot: the server refused the commands with context flags ({}), registering them without",
                error_text(&error)
            );
            let plain: Vec<Command> = commands.iter().map(|c| command_of(c, id, false)).collect();
            interaction.set_guild_commands(id, &plain).await.map_err(bot_error)?;
        }
        // Global commands would show up on every server and in direct messages: there must be none.
        let global = interaction
            .global_commands()
            .await
            .map_err(bot_error)?
            .models()
            .await
            .map_err(|e| BotError::new(describe_error(&e)))?;
        if !global.is_empty() {
            interaction.set_global_commands(&[]).await.map_err(bot_error)?;
        }
        Ok(())
    }

    async fn member_roles(&self, guild_id: u64, user_id: u64) -> Result<Vec<u64>, BotError> {
        let member = self
            .http
            .guild_member(guild(guild_id)?, user(user_id)?)
            .await
            .map_err(bot_error)?
            .model()
            .await
            .map_err(|e| BotError::new(describe_error(&e)))?;
        Ok(member.roles.iter().map(|r| r.get()).collect())
    }

    fn snapshot(&self, guild_id: u64, admin_channel_id: u64) -> Option<BotGuildSnapshot> {
        let id = guild(guild_id).ok()?;
        let cached = self.cache.guild(id)?;
        let name = cached.name().to_string();
        drop(cached);
        let me = self.current_user_id();
        let role_ids =
            self.cache.guild_roles(id).map(|roles| roles.iter().map(|r| r.get()).collect()).unwrap_or_default();
        let other_guild_ids = self.cache.iter().guilds().map(|g| g.key().get()).filter(|g| *g != guild_id).collect();
        let bot_is_administrator = me
            .and_then(|me| self.cache.permissions().root(me, id).ok())
            .map(|p| p.contains(Permissions::ADMINISTRATOR));
        let admin_channel = (admin_channel_id != 0).then(|| {
            let Some(channel_id) = Id::<ChannelMarker>::new_checked(admin_channel_id) else {
                return BotChannelAccess {
                    exists: false,
                    in_guild: false,
                    can_view: false,
                    can_send: false,
                    can_embed: false,
                };
            };
            let Some(cached) = self.cache.channel(channel_id) else {
                return BotChannelAccess {
                    exists: false,
                    in_guild: false,
                    can_view: false,
                    can_send: false,
                    can_embed: false,
                };
            };
            let in_guild = cached.guild_id == Some(id);
            let thread = cached.kind.is_thread();
            drop(cached);
            match (in_guild, me.and_then(|me| self.cache.permissions().in_channel(me, channel_id).ok())) {
                (true, Some(permissions)) => BotChannelAccess {
                    exists: true,
                    in_guild: true,
                    can_view: permissions.contains(Permissions::VIEW_CHANNEL),
                    can_send: permissions.contains(if thread {
                        Permissions::SEND_MESSAGES_IN_THREADS
                    } else {
                        Permissions::SEND_MESSAGES
                    }),
                    can_embed: permissions.contains(Permissions::EMBED_LINKS),
                },
                _ => BotChannelAccess { exists: true, in_guild, can_view: false, can_send: false, can_embed: false },
            }
        });
        Some(BotGuildSnapshot {
            guild_id,
            guild_name: name,
            role_ids,
            other_guild_ids,
            bot_is_administrator,
            admin_channel,
            latency_ms: self.latency.load(Ordering::SeqCst),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_registry::build_commands;
    use crate::handler::slash_commands;
    use crate::interaction::{BotQuestion, BotReasonModal, BotReply};
    use crate::render::{render_modal, render_reply};

    #[test]
    fn commands_are_server_only_and_fall_back_without_flags() {
        let built = build_commands(&slash_commands()).unwrap();
        let guild = Id::new(100_000_000_000_000_001);
        let flagged: Vec<Command> = built.iter().map(|c| command_of(c, guild, true)).collect();
        assert!(
            flagged
                .iter()
                .all(|c| c.contexts == Some(vec![InteractionContextType::Guild]) && c.guild_id == Some(guild))
        );
        #[allow(deprecated)]
        let dm = flagged.iter().all(|c| c.dm_permission == Some(false));
        assert!(
            dm && flagged.iter().all(|c| c.integration_types == Some(vec![ApplicationIntegrationType::GuildInstall]))
        );
        let plain: Vec<Command> = built.iter().map(|c| command_of(c, guild, false)).collect();
        assert!(plain.iter().all(|c| c.contexts.is_none() && c.integration_types.is_none()));
        let restart = flagged.iter().find(|c| c.name == "restart").unwrap();
        let postpone = restart.options.iter().find(|o| o.name == "postpone").unwrap();
        assert_eq!(postpone.kind, CommandOptionType::SubCommand);
        let minutes = postpone.options.as_ref().unwrap().iter().find(|o| o.name == "minutes").unwrap();
        assert!(minutes.min_value == Some(CommandOptionValue::Integer(1)) && minutes.required == Some(true));
        let json = serde_json::to_value(&flagged).unwrap();
        assert!(json.to_string().contains("\"contexts\":[0]"));
    }

    #[test]
    fn answers_switch_mentions_off() {
        let reply = BotReply {
            text: "@everyone".into(),
            embeds: None,
            question: Some(BotQuestion::Confirm {
                nonce: "A".repeat(22),
                confirm_label: "OK".into(),
                cancel_label: "Nein".into(),
            }),
        };
        let data = response_data(&render_reply(&reply), true);
        let json = serde_json::to_value(&data).unwrap();
        assert_eq!(json["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(json["flags"], 64);
        let modal = modal_data(&render_modal(&BotReasonModal {
            nonce: "B".repeat(22),
            title: "Stopp (5 Min) – Grund".into(),
            label: "Grund".into(),
            placeholder: "z. B.".into(),
            max_length: 100,
        }));
        let json = serde_json::to_value(&modal).unwrap().to_string();
        assert!(json.contains("tb1:rs:") && json.contains("\"reason\""));
    }
}
