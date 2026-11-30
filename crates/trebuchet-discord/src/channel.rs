//! The public status messages and notes (port of `DiscordNetChannelClient.cs`). It writes only to the channel it is given,
//! and only when that channel belongs to the one server the bot works for. Nothing here fails outward: a failure is
//! logged and reported as `None` or a failed result.

use crate::command::bot_id;
use crate::discord_log::clean_line;
use crate::interaction::{BotChannelClient, BotEditResult, BotError};
use crate::render::{OutgoingMessage, render_note, render_status};
use crate::status_message::BotStatusMessage;
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// Sending to and editing in a channel (port of `IBotChannelTransport`). Mentions are always switched off.
#[async_trait]
pub trait ChannelTransport: Send + Sync {
    /// The server of a channel the bot knows, `None` when it does not know it (or it is no server channel).
    fn guild_of(&self, channel_id: u64) -> Result<Option<u64>, BotError>;
    /// Sends a message; the ID of the new one.
    async fn send(&self, channel_id: u64, message: &OutgoingMessage) -> Result<u64, BotError>;
    /// Edits a message; `Ok(false)` when it does not exist (any more).
    async fn modify(&self, channel_id: u64, message_id: u64, message: &OutgoingMessage) -> Result<bool, BotError>;
}

/// The server the bot works for right now, 0 when not connected.
pub type GuildSource = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The channel client of the bot (port of `DiscordNetChannelClient`).
pub struct GuardedChannelClient {
    transport: Arc<dyn ChannelTransport>,
    guild_id: GuildSource,
    refused: Mutex<HashSet<u64>>,
}

impl GuardedChannelClient {
    /// A client writing through `transport` into channels of the server `guild_id` names.
    pub fn new(transport: Arc<dyn ChannelTransport>, guild_id: GuildSource) -> Self {
        Self { transport, guild_id, refused: Mutex::new(HashSet::new()) }
    }

    fn is_allowed(&self, channel_id: u64) -> bool {
        let channel_guild =
            if bot_id::is_valid(channel_id) { self.transport.guild_of(channel_id).ok().flatten() } else { None };
        if is_allowed_channel(channel_guild, (self.guild_id)()) {
            if let Ok(mut refused) = self.refused.lock() {
                refused.remove(&channel_id);
            }
            return true;
        }
        // Once per channel, not every 10 seconds for every server.
        let first = self.refused.lock().map(|mut r| r.insert(channel_id)).unwrap_or(false);
        if first {
            tracing::warn!(
                "Discord bot: refused to write to channel {channel_id}, it is not a known channel of the configured server"
            );
        }
        false
    }
}

/// Only a channel the bot knows on the server it works for (`IsAllowedChannel`). Not connected: nothing.
pub fn is_allowed_channel(channel_guild: Option<u64>, configured_guild: u64) -> bool {
    bot_id::is_valid(configured_guild) && channel_guild == Some(configured_guild)
}

#[async_trait]
impl BotChannelClient for GuardedChannelClient {
    async fn post_status(&self, channel_id: u64, message: &BotStatusMessage) -> Option<u64> {
        if !self.is_allowed(channel_id) {
            return None;
        }
        match self.transport.send(channel_id, &render_status(message)).await {
            Ok(id) => Some(id),
            Err(error) => {
                tracing::warn!(
                    "Discord bot: could not post the status message in channel {channel_id}: {}",
                    clean_line(&error.0)
                );
                None
            }
        }
    }

    async fn edit_status(&self, channel_id: u64, message_id: u64, message: &BotStatusMessage) -> BotEditResult {
        if message_id == 0 {
            return BotEditResult::Gone;
        }
        if !self.is_allowed(channel_id) {
            return BotEditResult::Failed;
        }
        match self.transport.modify(channel_id, message_id, &render_status(message)).await {
            Ok(true) => BotEditResult::Edited,
            Ok(false) => BotEditResult::Gone,
            Err(error) => {
                tracing::warn!(
                    "Discord bot: could not edit status message {message_id} in channel {channel_id}: {}",
                    clean_line(&error.0)
                );
                BotEditResult::Failed
            }
        }
    }

    async fn post_note(&self, channel_id: u64, text: &str) -> Result<(), BotError> {
        if !self.is_allowed(channel_id) {
            return Ok(());
        }
        if let Err(error) = self.transport.send(channel_id, &render_note(text)).await {
            tracing::warn!("Discord bot: could not post a note in channel {channel_id}: {}", clean_line(&error.0));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus, build_status_message};
    use crate::texts::BotTexts;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const GUILD: u64 = 100_000_000_000_000_001;
    const OTHER_GUILD: u64 = 100_000_000_000_000_002;
    const CHANNEL: u64 = 400_000_000_000_000_001;
    const OTHER_CHANNEL: u64 = 400_000_000_000_000_002;

    #[derive(Default)]
    struct FakeChannelTransport {
        channels: HashMap<u64, u64>,
        calls: Mutex<Vec<(String, u64, u64, OutgoingMessage)>>,
        exists: AtomicBool,
        failure: AtomicBool,
        lookup_fails: AtomicBool,
        next: AtomicU64,
    }

    #[async_trait]
    impl ChannelTransport for FakeChannelTransport {
        fn guild_of(&self, channel_id: u64) -> Result<Option<u64>, BotError> {
            if self.lookup_fails.load(Ordering::SeqCst) {
                return Err(BotError::new("lookup"));
            }
            Ok(self.channels.get(&channel_id).copied())
        }

        async fn send(&self, channel_id: u64, message: &OutgoingMessage) -> Result<u64, BotError> {
            if self.failure.load(Ordering::SeqCst) {
                return Err(BotError::new("broken"));
            }
            let id = self.next.fetch_add(1, Ordering::SeqCst) + 1_000;
            self.calls.lock().unwrap().push(("send".into(), channel_id, id, message.clone()));
            Ok(id)
        }

        async fn modify(&self, channel_id: u64, message_id: u64, message: &OutgoingMessage) -> Result<bool, BotError> {
            if self.failure.load(Ordering::SeqCst) {
                return Err(BotError::new("broken"));
            }
            self.calls.lock().unwrap().push(("modify".into(), channel_id, message_id, message.clone()));
            Ok(self.exists.load(Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn only_channels_of_the_server_of_the_bot() {
        let transport = Arc::new(FakeChannelTransport {
            channels: HashMap::from([(CHANNEL, GUILD), (OTHER_CHANNEL, OTHER_GUILD)]),
            exists: AtomicBool::new(true),
            ..Default::default()
        });
        let guild = Arc::new(AtomicU64::new(GUILD));
        let source = guild.clone();
        let client = GuardedChannelClient::new(transport.clone(), Arc::new(move || source.load(Ordering::SeqCst)));
        let status =
            BotServerStatus::new(0, "Exiles", BotServerState::Online, 1, 10, None, BotPendingAction::None, None, None);
        let model = build_status_message(&status, &BotTexts::GERMAN, chrono::Utc::now());
        let posted = client.post_status(CHANNEL, &model).await.expect("posted");
        let calls = transport.calls.lock().unwrap().clone();
        assert!(
            calls.len() == 1
                && calls[0].1 == CHANNEL
                && calls[0].3.embeds.len() == 1
                && calls[0].3.rows.iter().all(|r| r.len() <= 5)
        );
        assert!(
            client.post_status(OTHER_CHANNEL, &model).await.is_none()
                && client.post_status(OTHER_CHANNEL + 7, &model).await.is_none()
        );
        assert!(client.post_status(0, &model).await.is_none());
        assert_eq!(client.edit_status(OTHER_CHANNEL, 5, &model).await, BotEditResult::Failed);
        client.post_note(OTHER_CHANNEL, "note").await.unwrap();
        assert_eq!(transport.calls.lock().unwrap().len(), 1, "Never to another server or an unknown channel");
        assert_eq!(client.edit_status(CHANNEL, posted, &model).await, BotEditResult::Edited);
        transport.exists.store(false, Ordering::SeqCst);
        assert_eq!(client.edit_status(CHANNEL, posted, &model).await, BotEditResult::Gone);
        let before = transport.calls.lock().unwrap().len();
        assert!(
            client.edit_status(CHANNEL, 0, &model).await == BotEditResult::Gone
                && transport.calls.lock().unwrap().len() == before
        );
        client.post_note(CHANNEL, &format!("@everyone {}", "x".repeat(3000))).await.unwrap();
        let note = transport.calls.lock().unwrap().last().cloned().unwrap();
        assert!(note.0 == "send" && note.3.text.len() <= 2000 && note.3.embeds.is_empty());
        transport.failure.store(true, Ordering::SeqCst);
        assert!(client.post_status(CHANNEL, &model).await.is_none());
        assert_eq!(client.edit_status(CHANNEL, 5, &model).await, BotEditResult::Failed);
        assert!(client.post_note(CHANNEL, "x").await.is_ok());
        transport.failure.store(false, Ordering::SeqCst);
        guild.store(0, Ordering::SeqCst);
        assert!(client.post_status(CHANNEL, &model).await.is_none(), "Not connected: nowhere");
        guild.store(GUILD, Ordering::SeqCst);
        transport.lookup_fails.store(true, Ordering::SeqCst);
        assert!(client.post_status(CHANNEL, &model).await.is_none(), "An error in the lookup refuses");
        assert!(is_allowed_channel(Some(GUILD), GUILD) && !is_allowed_channel(None, GUILD));
        assert!(!is_allowed_channel(Some(OTHER_GUILD), GUILD) && !is_allowed_channel(Some(0), 0));
    }
}
