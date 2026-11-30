//! Answers one interaction (port of `DiscordNetResponder.cs`): where an answer goes depends on how the interaction was
//! acknowledged ([`BotAckKind`]). Every answer is private and mentions nobody. Errors of Discord are logged (without
//! secrets) and swallowed: the handler has done its work already.

use crate::discord_log::clean_line;
use crate::interaction::{BotAckKind, BotError, BotReasonModal, BotReply, BotResponder};
use crate::render::{OutgoingMessage, RenderedModal, render_modal, render_reply};
use async_trait::async_trait;
use std::sync::Arc;

/// The ways to answer an interaction (port of `IBotInteractionTransport`). The real one is the Discord library; a fake
/// replaces it in the tests. Every message is sent with mentions switched off.
#[async_trait]
pub trait InteractionTransport: Send + Sync {
    /// Edits the message the acknowledgment refers to.
    async fn modify_original(&self, message: &OutgoingMessage) -> Result<(), BotError>;
    /// A further message, always private.
    async fn followup(&self, message: &OutgoingMessage) -> Result<(), BotError>;
    /// Removes the "thinking" message.
    async fn delete_original(&self) -> Result<(), BotError>;
    /// The window for the reason as the first answer to a menu choice (type 9).
    async fn respond_modal(&self, modal: &RenderedModal) -> Result<(), BotError>;
    /// The first answer replaces the message of the menu (type 7).
    async fn respond_update(&self, message: &OutgoingMessage) -> Result<(), BotError>;
    /// The first answer is a new private message (type 4).
    async fn respond_new(&self, message: &OutgoingMessage) -> Result<(), BotError>;
    /// Acknowledges without any visible change (type 6).
    async fn defer_update(&self) -> Result<(), BotError>;
    /// Acknowledges with "thinking" in a new private message (type 5).
    async fn defer_new(&self) -> Result<(), BotError>;
    /// The acknowledgment of the service before the handler runs (`DiscordBotService.AcknowledgeAsync`): our own private
    /// question is updated later (type 6), anything else gets "thinking" in a new private message (type 5).
    async fn acknowledge(&self, ack: BotAckKind) -> Result<(), BotError> {
        if ack == BotAckKind::UpdateQuestion { self.defer_update().await } else { self.defer_new().await }
    }
}

/// Where an answer goes (port of `BotReplyTarget`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotReplyTarget {
    /// The message of the acknowledgment.
    Original,
    /// A new private message.
    Followup,
}

/// Where an answer goes (`TargetOf`). `NewPrivateMessage`/`LazyPrivate`: the first answer fills the "thinking" message,
/// later ones are new. `UpdateQuestion`/`Lazy`: an update replaces the private question, a reply is a new message.
pub fn target_of(ack: BotAckKind, update: bool, original_used: bool) -> BotReplyTarget {
    match ack {
        BotAckKind::UpdateQuestion | BotAckKind::Lazy => {
            if update {
                BotReplyTarget::Original
            } else {
                BotReplyTarget::Followup
            }
        }
        _ if original_used => BotReplyTarget::Followup,
        _ => BotReplyTarget::Original,
    }
}

struct ResponderState {
    original_used: bool,
    acked: bool,
}

/// The responder of one interaction (port of `DiscordNetResponder`).
pub struct DiscordResponder {
    transport: Arc<dyn InteractionTransport>,
    ack: BotAckKind,
    state: tokio::sync::Mutex<ResponderState>,
}

impl DiscordResponder {
    /// A responder for an interaction acknowledged (or to be acknowledged) as `ack`.
    pub fn new(transport: Arc<dyn InteractionTransport>, ack: BotAckKind) -> Self {
        let acked = !matches!(ack, BotAckKind::Lazy | BotAckKind::LazyPrivate);
        Self { transport, ack, state: tokio::sync::Mutex::new(ResponderState { original_used: false, acked }) }
    }

    /// How it is acknowledged.
    pub fn ack(&self) -> BotAckKind {
        self.ack
    }

    /// A lazy interaction nobody answered yet is acknowledged now (`AcknowledgeAsync`): the handler takes too long.
    pub async fn acknowledge(&self) {
        let mut state = self.state.lock().await;
        if state.acked {
            return;
        }
        let result = if self.ack == BotAckKind::LazyPrivate {
            self.transport.defer_new().await
        } else {
            self.transport.defer_update().await
        };
        match result {
            Ok(()) => state.acked = true,
            Err(error) => tracing::debug!("Discord bot: could not acknowledge a menu choice: {}", clean_line(&error.0)),
        }
    }

    /// Removes the "thinking" message when the handler gave no answer, or acknowledges a menu nobody answered
    /// (`FinishAsync`).
    pub async fn finish(&self) {
        let mut state = self.state.lock().await;
        let result = async {
            if matches!(self.ack, BotAckKind::NewPrivateMessage | BotAckKind::LazyPrivate) && !state.original_used {
                if !state.acked {
                    self.transport.defer_new().await?;
                    state.acked = true;
                }
                self.transport.delete_original().await?;
            } else if !state.acked {
                self.transport.defer_update().await?;
                state.acked = true;
            }
            Ok::<(), BotError>(())
        }
        .await;
        if let Err(error) = result {
            tracing::debug!("Discord bot: could not remove the pending answer: {}", clean_line(&error.0));
        }
    }

    async fn send(&self, reply: BotReply, update: bool) {
        let mut state = self.state.lock().await;
        let message = render_reply(&reply);
        let result = if !state.acked {
            // The first answer of a lazy interaction is its acknowledgment. A command or a button of the status message never
            // replaces the message that was clicked (it is public): its answer is a new private message.
            let sent = if update && self.ack == BotAckKind::Lazy {
                self.transport.respond_update(&message).await
            } else {
                self.transport.respond_new(&message).await
            };
            if sent.is_ok() {
                state.acked = true;
                state.original_used = true;
            }
            sent
        } else if target_of(self.ack, update, state.original_used) == BotReplyTarget::Original {
            let sent = self.transport.modify_original(&message).await;
            if sent.is_ok() {
                state.original_used = true;
            }
            sent
        } else {
            self.transport.followup(&message).await
        };
        if let Err(error) = result {
            tracing::warn!("Discord bot: could not answer an interaction: {}", clean_line(&error.0));
        }
    }
}

#[async_trait]
impl BotResponder for DiscordResponder {
    async fn reply(&self, reply: BotReply) -> Result<(), BotError> {
        self.send(reply, false).await;
        Ok(())
    }

    async fn update(&self, reply: BotReply) -> Result<(), BotError> {
        self.send(reply, true).await;
        Ok(())
    }

    async fn show_modal(&self, modal: BotReasonModal) -> Result<bool, BotError> {
        let mut state = self.state.lock().await;
        // A window is only possible as the first answer, and only on the menu of a question.
        if state.acked || self.ack == BotAckKind::LazyPrivate {
            return Ok(false);
        }
        match self.transport.respond_modal(&render_modal(&modal)).await {
            Ok(()) => {
                state.acked = true;
                state.original_used = true;
                Ok(true)
            }
            Err(error) => {
                tracing::warn!("Discord bot: could not show the window for the reason: {}", clean_line(&error.0));
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::interaction::{BotChoice, BotQuestion};
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct FakeInteractionTransport {
        pub calls: Mutex<Vec<(String, Option<OutgoingMessage>)>>,
        pub failure: Option<String>,
    }

    impl FakeInteractionTransport {
        pub(crate) fn kinds(&self) -> Vec<String> {
            self.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect()
        }

        fn record(&self, kind: String, message: Option<&OutgoingMessage>) -> Result<(), BotError> {
            self.calls.lock().unwrap().push((kind, message.cloned()));
            match &self.failure {
                Some(failure) => Err(BotError::new(failure.clone())),
                None => Ok(()),
            }
        }
    }

    #[async_trait]
    impl InteractionTransport for FakeInteractionTransport {
        async fn modify_original(&self, message: &OutgoingMessage) -> Result<(), BotError> {
            self.record("modify".into(), Some(message))
        }
        async fn followup(&self, message: &OutgoingMessage) -> Result<(), BotError> {
            self.record("followup".into(), Some(message))
        }
        async fn delete_original(&self) -> Result<(), BotError> {
            self.record("delete".into(), None)
        }
        async fn respond_modal(&self, modal: &RenderedModal) -> Result<(), BotError> {
            self.record(format!("modal:{}", modal.title), None)
        }
        async fn respond_update(&self, message: &OutgoingMessage) -> Result<(), BotError> {
            self.record("respond-update".into(), Some(message))
        }
        async fn respond_new(&self, message: &OutgoingMessage) -> Result<(), BotError> {
            self.record("respond-new".into(), Some(message))
        }
        async fn defer_update(&self) -> Result<(), BotError> {
            self.record("defer".into(), None)
        }
        async fn defer_new(&self) -> Result<(), BotError> {
            self.record("defer-new".into(), None)
        }
    }

    fn modal() -> BotReasonModal {
        BotReasonModal {
            nonce: "A".repeat(22),
            title: "Stopp (5 Min) – Grund".into(),
            label: "l".into(),
            placeholder: "p".into(),
            max_length: 100,
        }
    }

    async fn run(ack: BotAckKind, steps: &[&str]) -> Vec<String> {
        let transport = Arc::new(FakeInteractionTransport::default());
        let responder = DiscordResponder::new(transport.clone(), ack);
        for step in steps {
            match *step {
                "reply" => responder.reply(BotReply::text("x")).await.unwrap(),
                "update" => responder.update(BotReply::text("x")).await.unwrap(),
                "ack" => responder.acknowledge().await,
                "modal" => {
                    responder.show_modal(modal()).await.unwrap();
                }
                _ => responder.finish().await,
            }
        }
        transport.kinds()
    }

    #[test]
    fn answer_targets() {
        use BotAckKind::*;
        use BotReplyTarget::*;
        assert_eq!(target_of(NewPrivateMessage, false, false), Original);
        assert_eq!(target_of(NewPrivateMessage, true, false), Original);
        assert_eq!(target_of(NewPrivateMessage, false, true), Followup);
        assert_eq!(target_of(NewPrivateMessage, true, true), Followup);
        assert_eq!(target_of(UpdateQuestion, true, false), Original);
        assert_eq!(target_of(UpdateQuestion, true, true), Original);
        assert_eq!(target_of(UpdateQuestion, false, false), Followup);
    }

    #[tokio::test]
    async fn where_answers_go() {
        use BotAckKind::*;
        let fresh = Arc::new(FakeInteractionTransport::default());
        let responder = DiscordResponder::new(fresh.clone(), NewPrivateMessage);
        let question = BotQuestion::Select {
            nonce: "A".repeat(22),
            placeholder: "Minuten".into(),
            choices: vec![BotChoice { label: "15".into(), value: "15".into() }],
        };
        responder.reply(BotReply { text: "eins".into(), embeds: None, question: Some(question) }).await.unwrap();
        responder.reply(BotReply::text("zwei")).await.unwrap();
        responder.update(BotReply::text("drei")).await.unwrap();
        responder.finish().await;
        assert_eq!(fresh.kinds(), ["modify", "followup", "followup"]);
        assert_eq!(run(NewPrivateMessage, &["finish"]).await, ["delete"]);
        assert_eq!(
            run(LazyPrivate, &["reply", "update", "reply", "finish"]).await,
            ["respond-new", "followup", "followup"]
        );
        assert_eq!(run(LazyPrivate, &["update"]).await, ["respond-new"], "never replaces the public message");
        assert_eq!(
            run(LazyPrivate, &["ack", "ack", "reply", "reply", "finish"]).await,
            ["defer-new", "modify", "followup"]
        );
        assert_eq!(run(LazyPrivate, &["finish"]).await, ["defer-new", "delete"]);
        assert_eq!(run(LazyPrivate, &["ack", "finish"]).await, ["defer-new", "delete"]);
        assert!(run(LazyPrivate, &["modal"]).await.is_empty(), "A command can not open the window");
        let update = Arc::new(FakeInteractionTransport::default());
        let responder = DiscordResponder::new(update.clone(), UpdateQuestion);
        responder.update(BotReply::text("Erledigt")).await.unwrap();
        responder.reply(BotReply::text("Noch etwas")).await.unwrap();
        responder.finish().await;
        assert_eq!(update.kinds(), ["modify", "followup"]);
        let first = update.calls.lock().unwrap()[0].1.clone().unwrap();
        assert!(first.rows.is_empty() && first.text == "Erledigt", "The old buttons of the question go away");
        assert_eq!(run(Lazy, &["modal", "finish"]).await, ["modal:Stopp (5 Min) – Grund"]);
        assert_eq!(run(Lazy, &["ack", "modal"]).await, ["defer"], "After the acknowledgment no window is possible");
        assert_eq!(run(Lazy, &["update", "reply", "finish"]).await, ["respond-update", "followup"]);
        assert_eq!(run(Lazy, &["reply", "update"]).await, ["respond-new", "modify"]);
        assert_eq!(run(Lazy, &["finish"]).await, ["defer"]);
        assert_eq!(run(Lazy, &["ack", "update", "finish"]).await, ["defer", "modify"]);
        assert!(run(NewPrivateMessage, &["modal"]).await.is_empty(), "Only a menu choice can open the window");
        let failing =
            Arc::new(FakeInteractionTransport { failure: Some("Unknown interaction".into()), ..Default::default() });
        let responder = DiscordResponder::new(failing.clone(), Lazy);
        assert!(!responder.show_modal(modal()).await.unwrap(), "A refused window is reported as not shown");
        let broken = Arc::new(FakeInteractionTransport { failure: Some("broken".into()), ..Default::default() });
        let responder = DiscordResponder::new(broken.clone(), NewPrivateMessage);
        assert!(responder.reply(BotReply::text("x")).await.is_ok());
        responder.finish().await;
        assert_eq!(broken.kinds().len(), 2, "A failed answer throws nothing");
    }
}
