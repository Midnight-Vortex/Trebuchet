//! The whole flow after Discord delivered a command or a click (port of `BotInteractionHandlerChecks.cs`): gate,
//! questions, action, audit, answer. Everything runs against fakes.

use crate::actions::{BotActionOutcome, BotActionResult, BotUpdateInfo};
use crate::audit::{BotAuditLog, BotAuditResult};
use crate::audit_feed::BotAuditChannelFeed;
use crate::authorizer::PUBLIC_DENY_MESSAGE;
use crate::command::BotCommand;
use crate::config::DiscordBotConfig;
use crate::fakes::*;
use crate::gate::BotGuard;
use crate::handler::BotInteractionHandler;
use crate::input_rules::MAX_REASON_LENGTH;
use crate::interaction::{BotInteraction, BotInteractionKind, BotQuestion, REASON_FIELD};
use crate::policy::BotPolicy;
use crate::policy::tests::{CHANNEL, GUILD, OPERATOR, OTHER_CHANNEL, OTHER_ROLE, ROLE, STRANGER, SUPER_ADMIN};
use crate::questions::{BotPendingActions, BotPostponeBudget, custom_id};
use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use crate::texts::BotMessages;
use crate::util::format_template;
use chrono::{TimeDelta, TimeZone, Utc};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub(crate) const AUDIT_CHANNEL: u64 = 500_000_000_000_000_001;
const DE: &BotMessages = &BotMessages::GERMAN;

pub(crate) fn config(change: impl FnOnce(&mut DiscordBotConfig)) -> DiscordBotConfig {
    let mut config = DiscordBotConfig {
        guild_id: GUILD,
        super_admin_user_id: SUPER_ADMIN,
        audit_channel_id: AUDIT_CHANNEL,
        ..Default::default()
    };
    config.add_user(OPERATOR);
    config.add_role(ROLE);
    config.set_admin_channel(CHANNEL).unwrap();
    change(&mut config);
    config
}

pub(crate) fn policy(config: &DiscordBotConfig) -> BotPolicy {
    let result = BotPolicy::create(Some(config));
    result.policy.unwrap_or_else(|| panic!("settings of the check are invalid: {:?}", result.issues))
}

fn all_on(limit: Option<i32>) -> DiscordBotConfig {
    config(|c| {
        for command in BotCommand::ALL {
            c.set_enabled(command, true);
        }
        if let Some(limit) = limit {
            c.critical_limit = limit;
        }
    })
}

fn two_servers() -> Vec<BotServerStatus> {
    vec![
        BotServerStatus::new(
            0,
            "Exiled Lands",
            BotServerState::Online,
            12,
            40,
            Some(Utc.with_ymd_and_hms(2026, 10, 23, 8, 0, 0).unwrap()),
            BotPendingAction::None,
            None,
            None,
        ),
        BotServerStatus::new(
            1,
            "Siptah",
            BotServerState::Online,
            3,
            40,
            Some(Utc.with_ymd_and_hms(2026, 10, 23, 9, 0, 0).unwrap()),
            BotPendingAction::Restart,
            None,
            None,
        ),
    ]
}

struct Rig {
    actions: Arc<FakeActions>,
    settings: Arc<FakeSettings>,
    client: Arc<FakeChannel>,
    clock: TestClock,
    pending: Arc<BotPendingActions>,
    audit: Arc<BotAuditLog>,
    feed: Arc<BotAuditChannelFeed>,
    handler: BotInteractionHandler,
    after_actions: Arc<AtomicUsize>,
    id: AtomicU64,
    _folder: tempfile::TempDir,
}

impl Rig {
    fn new(config: DiscordBotConfig) -> Self {
        Self::with_timeout(config, Duration::from_secs(5))
    }

    fn with_timeout(config: DiscordBotConfig, timeout: Duration) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let actions = FakeActions::with(two_servers());
        let settings =
            FakeSettings::new(Some(policy(&config)), config.allowed_channel_ids.first().copied().unwrap_or(0));
        let client = Arc::new(FakeChannel::default());
        let clock = TestClock::start();
        let pending = Arc::new(BotPendingActions::new());
        let audit = Arc::new(BotAuditLog::new(folder.path().join("audit"), 200));
        let names = actions.clone();
        let policy_settings = settings.clone();
        let feed = BotAuditChannelFeed::new(
            audit.clone(),
            client.clone(),
            Arc::new(move || policy_settings.policy.lock().unwrap().clone()),
            Arc::new(move |i| names.statuses.lock().unwrap().iter().find(|x| x.instance == i).map(|x| x.name.clone())),
            None,
            None,
            Duration::ZERO,
        );
        feed.start();
        let mut handler = BotInteractionHandler::new(
            actions.clone(),
            Arc::new(BotGuard::new(Some(clock.clock()))),
            pending.clone(),
            audit.clone(),
            settings.clone(),
            clock.clock(),
        );
        handler.action_timeout = timeout;
        let after_actions = Arc::new(AtomicUsize::new(0));
        let counter = after_actions.clone();
        handler.set_after_action(Some(Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
        })));
        Self {
            actions,
            settings,
            client,
            clock,
            pending,
            audit,
            feed,
            handler,
            after_actions,
            id: AtomicU64::new(0),
            _folder: folder,
        }
    }

    async fn run(&self, interaction: BotInteraction) -> FakeResponder {
        self.run_after(interaction, 4.0).await
    }

    async fn run_after(&self, interaction: BotInteraction, advance_seconds: f64) -> FakeResponder {
        self.clock.advance_seconds(advance_seconds);
        let responder = FakeResponder::default();
        self.handler.handle(&interaction, &responder, &CancellationToken::new()).await;
        // The audit channel is told in the background: wait until it was.
        self.feed.flush(Duration::from_secs(5)).await;
        responder
    }

    fn next_id(&self) -> u64 {
        self.id.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn base(&self, kind: BotInteractionKind, name: &str, user: u64) -> BotInteraction {
        BotInteraction {
            interaction_id: self.next_id(),
            kind,
            user_id: user,
            user_name: format!("User{user}"),
            is_human: true,
            guild_id: Some(GUILD),
            channel_id: Some(CHANNEL),
            role_ids: vec![ROLE],
            name: name.into(),
            numbers: HashMap::new(),
            texts: HashMap::new(),
            values: Vec::new(),
        }
    }

    fn slash(&self, path: &str) -> BotInteraction {
        self.base(BotInteractionKind::Slash, path, OPERATOR)
    }

    fn slash_by(&self, path: &str, user: u64) -> BotInteraction {
        self.base(BotInteractionKind::Slash, path, user)
    }

    fn slash_n(&self, path: &str, user: u64, numbers: HashMap<String, i64>) -> BotInteraction {
        BotInteraction { numbers, ..self.base(BotInteractionKind::Slash, path, user) }
    }

    fn button(&self, custom_id: &str) -> BotInteraction {
        self.base(BotInteractionKind::Button, custom_id, OPERATOR)
    }

    fn button_by(&self, custom_id: &str, user: u64) -> BotInteraction {
        self.base(BotInteractionKind::Button, custom_id, user)
    }

    fn action(&self, command: BotCommand, instance: i32) -> BotInteraction {
        self.button(&custom_id::for_action(command, instance).unwrap())
    }

    fn action_by(&self, command: BotCommand, instance: i32, user: u64) -> BotInteraction {
        self.button_by(&custom_id::for_action(command, instance).unwrap(), user)
    }

    fn select(&self, nonce: &str, value: &str) -> BotInteraction {
        self.select_by(nonce, value, OPERATOR)
    }

    fn select_by(&self, nonce: &str, value: &str, user: u64) -> BotInteraction {
        BotInteraction {
            values: vec![value.into()],
            ..self.base(BotInteractionKind::Select, &custom_id::for_postpone_select(nonce), user)
        }
    }

    fn modal(&self, nonce: &str, reason: Option<&str>) -> BotInteraction {
        self.modal_by(nonce, reason, OPERATOR)
    }

    fn modal_by(&self, nonce: &str, reason: Option<&str>, user: u64) -> BotInteraction {
        let mut texts = HashMap::new();
        if let Some(reason) = reason {
            texts.insert(REASON_FIELD.to_string(), reason.to_string());
        }
        BotInteraction { texts, ..self.base(BotInteractionKind::Modal, &custom_id::for_reason_modal(nonce), user) }
    }

    fn click(&self, question: &BotQuestion, confirm: bool, user: u64) -> BotInteraction {
        let id =
            if confirm { custom_id::for_confirm(question.nonce()) } else { custom_id::for_cancel(question.nonce()) };
        self.button_by(&id, user)
    }

    fn denied(&self, detail: &str) -> bool {
        self.audit.recent().iter().any(|x| x.detail == detail)
    }
}

fn n(instance: i64, minutes: Option<i64>, delay: Option<i64>) -> HashMap<String, i64> {
    let mut map = HashMap::from([("instance".to_string(), instance)]);
    if let Some(m) = minutes {
        map.insert("minutes".into(), m);
    }
    if let Some(d) = delay {
        map.insert("delay".into(), d);
    }
    map
}

fn select_nonce(responder: &FakeResponder) -> String {
    match responder.last().question {
        Some(BotQuestion::Select { nonce, .. }) => nonce,
        other => panic!("expected a menu, got {other:?}"),
    }
}

fn question(responder: &FakeResponder) -> BotQuestion {
    responder.last().question.expect("a question")
}

#[tokio::test]
async fn refusals_are_neutral_and_do_nothing() {
    let rig = Rig::new(config(|_| {}));
    let refusals = [
        rig.run(rig.slash_by("status", STRANGER)).await,
        rig.run(BotInteraction { role_ids: vec![OTHER_ROLE], ..rig.slash("status") }).await,
        rig.run(BotInteraction { channel_id: Some(OTHER_CHANNEL), ..rig.slash("status") }).await,
        rig.run(BotInteraction { guild_id: Some(GUILD + 1), ..rig.slash("status") }).await,
        rig.run(BotInteraction { is_human: false, ..rig.slash_by("status", STRANGER + 1) }).await,
        rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await,
        rig.run(rig.slash("update")).await,
        rig.run(BotInteraction { role_ids: vec![OTHER_ROLE], ..rig.slash_n("start", SUPER_ADMIN, n(0, None, None)) })
            .await,
    ];
    assert!(refusals.iter().all(|r| {
        let last = r.last();
        r.replies().len() == 1 && last.text == PUBLIC_DENY_MESSAGE && last.embeds.is_none() && last.question.is_none()
    }));
    assert!(rig.actions.calls() == 0 && rig.pending.count() == 0, "A refused request does nothing and asks nothing");
    assert_eq!(rig.audit.recent().iter().filter(|x| x.result == BotAuditResult::Denied).count(), refusals.len());
    assert!(rig.denied("MissingRole") && rig.denied("WrongChannel") && rig.denied("CommandDisabled"));

    // The super admin always has every right: the switches only limit the others.
    let super_rig = Rig::new(config(|_| {}));
    for command in ["stop", "restart now", "start", "update"] {
        let numbers = if command == "update" { HashMap::new() } else { n(0, None, None) };
        let asked = super_rig.run(super_rig.slash_n(command, SUPER_ADMIN, numbers)).await;
        assert!(
            asked.replies().len() == 1 && asked.last_text() != PUBLIC_DENY_MESSAGE && asked.last().question.is_some(),
            "{command}"
        );
    }
    assert_eq!(super_rig.actions.executed(), 0, "Nothing runs before the confirmation");
    let tries = super_rig.run(super_rig.slash_n("stop", OPERATOR, n(0, None, None))).await;
    assert!(tries.last_text() == PUBLIC_DENY_MESSAGE && tries.last().question.is_none());

    // Lockout after repeated refusals, then silence.
    let locked = Rig::new(config(|_| {}));
    for _ in 0..5 {
        locked.run(locked.slash_by("status", STRANGER)).await;
    }
    assert!(locked.audit.recent().iter().any(|x| x.result == BotAuditResult::LockedOut));
    assert!(locked.client.notes().iter().any(|(c, t)| *c == AUDIT_CHANNEL && t.starts_with("🔒 Gesperrt:")));
    assert!(
        locked.run(locked.slash_by("status", STRANGER)).await.replies().is_empty(),
        "A locked out user gets no answer"
    );
    assert_eq!(locked.run(locked.slash("status")).await.replies().len(), 1, "Others are not affected");
    let notes = locked.client.note_texts();
    assert!(notes.iter().any(|t| t.contains("<@200000000000000003>")));
    assert!(notes.iter().all(|t| t.contains("<@") && !t.contains("(User")), "Notes never carry the free text name");

    let no_policy = Rig::new(config(|_| {}));
    no_policy.settings.set_policy(None);
    assert_eq!(no_policy.run(no_policy.slash_by("status", SUPER_ADMIN)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(no_policy.actions.calls(), 0);
}

#[tokio::test]
async fn status_and_unknown_commands() {
    let rig = Rig::new(config(|_| {}));
    let status = rig.run(rig.slash("status")).await;
    let embeds = status.last().embeds.unwrap();
    assert!(
        status.replies().len() == 1
            && !status.replies()[0].0
            && embeds.len() == 2
            && embeds[0].title.contains("Exiled Lands")
    );
    let one = rig.run(rig.slash_n("status", OPERATOR, n(1, None, None))).await.last().embeds.unwrap();
    assert!(one.len() == 1 && one[0].title.contains("Siptah"));
    assert_eq!(rig.run(rig.slash_n("status", OPERATOR, n(7, None, None))).await.last_text(), DE.unknown_server);
    assert_eq!(rig.run(rig.slash("nonsense")).await.last_text(), DE.unknown_request);
    assert_eq!(rig.run(rig.slash_by("nonsense", STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    rig.actions.instance_count.store(0, Ordering::SeqCst);
    rig.actions.statuses.lock().unwrap().clear();
    assert_eq!(rig.run(rig.slash("status")).await.last_text(), DE.no_servers);
}

#[tokio::test]
async fn postpone_by_command() {
    let rig = Rig::new(config(|_| {}));
    let mut interaction = rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None));
    interaction.texts.insert("reason".into(), "Event {servername}\r\nnow".into());
    let postponed = rig.run(interaction).await;
    assert_eq!(rig.actions.done(), ["postpone 0 30 Discord: Event servername now"]);
    assert!(postponed.last_text() == "Verschoben um 30 Min." && rig.after_actions.load(Ordering::SeqCst) == 1);
    assert!(rig.audit.recent().iter().any(|x| x.result == BotAuditResult::Executed
        && x.command == Some(BotCommand::Postpone)
        && x.parameters.contains("minutes=30")));
    for minutes in [0, 361, -5] {
        assert_eq!(
            rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(minutes), None))).await.last_text(),
            DE.invalid_input
        );
    }
    assert_eq!(
        rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, None, None))).await.last_text(),
        DE.invalid_input
    );
    assert_eq!(
        rig.run(rig.slash_n("restart postpone", OPERATOR, n(9, Some(30), None))).await.last_text(),
        DE.unknown_server
    );
    assert_eq!(rig.actions.executed(), 1, "Nothing was done for refused inputs");
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::NothingPending));
    assert_eq!(
        rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None))).await.last_text(),
        DE.nothing_pending
    );
    rig.actions.set_result(BotActionResult::failed("secret detail C:\\path"));
    let failed = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None))).await;
    assert!(failed.last_text() == DE.failed && !failed.last_text().contains("secret"));
    rig.actions.set_hook(Some(Arc::new(|| Box::pin(async { panic!("boom") }))));
    let thrown = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None))).await;
    assert!(thrown.last_text() == DE.failed && rig.audit.recent().iter().any(|x| x.result == BotAuditResult::Failed));
}

#[tokio::test]
async fn postpone_by_button_menu_and_window() {
    let rig = Rig::new(config(|_| {}));
    let button = rig.run(rig.action(BotCommand::Postpone, 1)).await;
    let Some(BotQuestion::Select { nonce: menu, choices, .. }) = button.last().question else { panic!("a menu") };
    assert!(!button.replies()[0].0 && rig.pending.count() == 1);
    assert_eq!(choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(), ["15", "30", "60", "120", "180", "360"]);
    assert_eq!(
        choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
        ["15 Min", "30 Min", "1 Std", "2 Std", "3 Std", "6 Std"]
    );
    let picked = rig.run(rig.select(&menu, "60")).await;
    let window = picked.modals().first().cloned().expect("the reason window");
    assert!(
        picked.replies().is_empty() && rig.actions.executed() == 0 && window.title == "Verschieben um 1 Std – Grund"
    );
    assert!(window.max_length == MAX_REASON_LENGTH && rig.pending.count() == 2);
    let submitted = rig.run(rig.modal(&window.nonce, Some("Wartung am Abend"))).await;
    assert_eq!(rig.actions.done(), ["postpone 1 60 Discord: Wartung am Abend"]);
    assert!(
        submitted.replies()[0].0
            && submitted.last_text() == "Verschoben um 1 Std."
            && submitted.last().question.is_none()
    );
    assert!(rig.client.note_texts().iter().any(|t| t.starts_with(
        "✅ Erledigt: Geplante Aktion verschieben: Server Siptah (Instanz 1), um 1 Std, Grund: Wartung am Abend"
    )));
    assert!(
        rig.run(rig.modal(&window.nonce, Some("again"))).await.last_text() == DE.expired && rig.actions.executed() == 1
    );
    let again = rig.run(rig.select(&menu, "60")).await;
    assert!(again.modals().len() == 1 && again.modals()[0].nonce != window.nonce && rig.actions.executed() == 1);

    // Left empty the window just confirms.
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let empty = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    rig.run(rig.modal(&empty.nonce, Some("   "))).await;
    assert_eq!(rig.actions.done().last().unwrap(), "postpone 1 30 Discord");

    let before = rig.actions.executed();
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let wrong = rig.run(rig.select(&menu, "61")).await;
    assert!(wrong.last_text() == DE.invalid_input && wrong.modals().is_empty() && rig.actions.executed() == before);
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    assert_eq!(rig.run(rig.select_by(&menu, "30", STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.select_by(&menu, "30", SUPER_ADMIN)).await.last_text(), DE.expired);
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    assert_eq!(
        rig.run_after(rig.select(&menu, "30"), 200.0).await.last_text(),
        DE.expired,
        "A menu runs out after two minutes"
    );

    // The window: only for its user, in its channel, once, for a while, and only as a window.
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let guarded = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    assert_eq!(rig.run(rig.modal_by(&guarded.nonce, Some("x"), STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.modal_by(&guarded.nonce, Some("x"), SUPER_ADMIN)).await.last_text(), DE.expired);
    let elsewhere =
        rig.run(BotInteraction { channel_id: Some(OTHER_CHANNEL), ..rig.modal(&guarded.nonce, Some("x")) }).await;
    assert!(!elsewhere.replies().is_empty() && rig.actions.executed() == before);
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let lingering = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    assert_eq!(rig.run_after(rig.modal(&lingering.nonce, Some("x")), 400.0).await.last_text(), DE.expired);
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    assert_eq!(rig.run(rig.button(&custom_id::for_reason_modal(&menu))).await.last_text(), DE.unknown_request);
    let as_menu = BotInteraction {
        values: vec!["30".into()],
        ..rig.base(BotInteractionKind::Select, &custom_id::for_reason_modal(&menu), OPERATOR)
    };
    assert!(rig.run(as_menu).await.modals().is_empty());
    let forged = BotInteraction {
        texts: HashMap::from([("reason".to_string(), "x".to_string())]),
        ..rig.base(BotInteractionKind::Modal, &custom_id::for_confirm(&menu), OPERATOR)
    };
    assert_eq!(
        rig.run(forged).await.last_text(),
        DE.unknown_request,
        "A window with the ID of a confirmation is no question of ours"
    );
    assert_eq!(rig.actions.executed(), before);

    // A code only answers the kind of question it was made for (and a wrong try does not use it up).
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let window = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    assert_eq!(rig.run(rig.modal(&menu, Some("x"))).await.last_text(), DE.expired);
    assert_eq!(rig.run(rig.button(&custom_id::for_confirm(&window.nonce))).await.last_text(), DE.expired);
    assert_eq!(rig.run(rig.button(&custom_id::for_confirm(&menu))).await.last_text(), DE.expired);
    assert_eq!(rig.run(rig.select(&window.nonce, "30")).await.last_text(), DE.expired);
    assert_eq!(rig.actions.executed(), before);
    rig.run(rig.modal(&window.nonce, None)).await;
    assert_eq!(rig.actions.executed(), before + 1, "the right code still works after those tries");
    let ask = question(&rig.run(rig.slash_n("restart now", SUPER_ADMIN, n(1, None, Some(10)))).await);
    assert_eq!(
        rig.run(rig.modal_by(ask.nonce(), Some("x"), SUPER_ADMIN)).await.last_text(),
        DE.expired,
        "no confirmation is skipped"
    );

    // What reaches the launcher is plain words.
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let long = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    rig.run(rig.modal(&long.nonce, Some(&format!("{{secret}}\nzwei {}", "x".repeat(300))))).await;
    let cleaned = rig.actions.done().last().unwrap().clone();
    assert!(
        !cleaned.contains('{')
            && !cleaned.contains('\n')
            && cleaned.len() <= "postpone 1 30 Discord: ".len() + MAX_REASON_LENGTH
    );
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let hostile = rig.run(rig.select(&menu, "30")).await.modals()[0].clone();
    rig.run(rig.modal(&hostile.nonce, Some("x\" & calc.exe & \" @everyone <@&1> | $(id)"))).await;
    assert_eq!(rig.actions.done().last().unwrap(), "postpone 1 30 Discord: x calc.exe everyone 1 (id)");

    // A window that can not be shown does nothing and leaves nothing open.
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let too_late = FakeResponder { modal_impossible: true, ..Default::default() };
    let open = rig.pending.count();
    rig.clock.advance_seconds(4.0);
    rig.handler.handle(&rig.select(&menu, "30"), &too_late, &CancellationToken::new()).await;
    assert!(too_late.last_text() == DE.failed && too_late.replies()[0].0 && rig.pending.count() == open);
    assert_eq!(rig.run(rig.action_by(BotCommand::Postpone, 1, STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.button("tb1:a:postpone:5")).await.last_text(), DE.unknown_request);
    assert_eq!(rig.run(rig.button_by("tb1:a:postpone:5", STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    let resume = rig.run(rig.action(BotCommand::Resume, 0)).await;
    assert!(rig.actions.done().last().unwrap() == "resume 0" && resume.last_text() == DE.resumed);
}

#[tokio::test]
async fn cancel_a_countdown() {
    let rig = Rig::new(config(|_| {}));
    let cancel = rig.run(rig.action(BotCommand::Cancel, 0)).await;
    assert!(rig.actions.done().last().unwrap() == "cancel 0" && cancel.last_text() == DE.countdown_cancelled);
    assert!(cancel.last().question.is_none() && cancel.modals().is_empty());
    let slash = rig.run(rig.slash_n("restart cancel", OPERATOR, n(1, None, None))).await;
    assert!(rig.actions.done().last().unwrap() == "cancel 1" && slash.last_text() == DE.countdown_cancelled);
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::NothingPending));
    assert_eq!(rig.run(rig.action(BotCommand::Cancel, 0)).await.last_text(), DE.nothing_to_cancel);
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::Done));
    let before = rig.actions.executed();
    assert_eq!(rig.run(rig.action_by(BotCommand::Cancel, 0, STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.button("tb1:a:cancel:5")).await.last_text(), DE.unknown_request);
    assert_eq!(
        rig.run(rig.slash_n("restart cancel", STRANGER, n(0, None, None))).await.last_text(),
        PUBLIC_DENY_MESSAGE
    );
    assert_eq!(rig.run(rig.slash("restart cancel")).await.last_text(), DE.invalid_input);
    assert_eq!(rig.actions.executed(), before);
    let off = Rig::new(config(|c| c.set_enabled(BotCommand::Cancel, false)));
    assert!(
        off.run(off.action(BotCommand::Cancel, 0)).await.last_text() == PUBLIC_DENY_MESSAGE
            && off.actions.executed() == 0
    );
    assert_eq!(off.run(off.action_by(BotCommand::Cancel, 0, SUPER_ADMIN)).await.last_text(), DE.countdown_cancelled);
}

#[tokio::test]
async fn critical_actions_ask_first() {
    let rig = Rig::new(config(|_| {}));
    assert!(
        rig.run(rig.action(BotCommand::Stop, 0)).await.last_text() == PUBLIC_DENY_MESSAGE && rig.pending.count() == 0
    );

    let rig = Rig::new(all_on(None));
    let ask = rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await;
    let confirm = question(&ask);
    assert!(
        rig.actions.executed() == 0
            && ask.last_text().contains("Server Exiled Lands")
            && ask.last_text().contains("5 Min")
    );
    let done = rig.run(rig.click(&confirm, true, OPERATOR)).await;
    assert!(rig.actions.done().last().unwrap() == "stop 0 5 " && done.replies()[0].0);
    assert_eq!(done.last_text(), "Stopp von Server Exiled Lands gestartet.");
    assert!(
        rig.client.notes().iter().any(|(c, t)| *c == AUDIT_CHANNEL
            && t.starts_with("✅ Erledigt: Server stoppen: Server Exiled Lands (Instanz 0)"))
    );
    let second = rig.run(rig.click(&confirm, true, OPERATOR)).await;
    assert!(second.last_text() == DE.expired && !second.replies()[0].0 && rig.actions.executed() == 1);

    let acted = Rig::new(all_on(None));
    acted.actions.set_result(BotActionResult {
        server_name: Some("Insel".into()),
        ..BotActionResult::new(BotActionOutcome::Done)
    });
    let restart = question(&acted.run(acted.slash_n("restart now", OPERATOR, n(0, None, None))).await);
    assert_eq!(
        acted.run(acted.click(&restart, true, OPERATOR)).await.last_text(),
        "Neustart von Server Insel gestartet."
    );

    let confirm = question(&rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await);
    let cancelled = rig.run(rig.click(&confirm, false, OPERATOR)).await;
    assert!(cancelled.last_text() == DE.cancelled && cancelled.replies()[0].0 && rig.actions.executed() == 1);
    assert_eq!(rig.run(rig.click(&confirm, true, OPERATOR)).await.last_text(), DE.expired);
    let confirm = question(&rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await);
    assert_eq!(rig.run(rig.click(&confirm, true, STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.click(&confirm, true, SUPER_ADMIN)).await.last_text(), DE.expired);
    assert_eq!(rig.run_after(rig.click(&confirm, true, OPERATOR), 40.0).await.last_text(), DE.expired);
    assert_eq!(rig.actions.executed(), 1);

    let now = rig.run(rig.slash_n("stop", OPERATOR, n(1, None, Some(0)))).await;
    assert!(now.last_text().contains("sofort"));
    rig.run(rig.click(&question(&now), true, OPERATOR)).await;
    assert_eq!(rig.actions.done().last().unwrap(), "stop 1 0 ");
    assert_eq!(rig.run(rig.slash_n("stop", OPERATOR, n(1, None, Some(61)))).await.last_text(), DE.invalid_input);
    assert_eq!(rig.run(rig.slash_n("stop", OPERATOR, n(1, None, Some(-1)))).await.last_text(), DE.invalid_input);
    assert_eq!(rig.run(rig.slash_n("stop", OPERATOR, n(5, None, None))).await.last_text(), DE.unknown_server);
    let restart = rig.run(rig.slash_n("restart now", OPERATOR, n(1, None, Some(10)))).await;
    rig.run(rig.click(&question(&restart), true, OPERATOR)).await;
    assert_eq!(rig.actions.done().last().unwrap(), "restart 1 10 ");

    // Start and update are for the super admin only, even when switched on.
    assert_eq!(rig.run(rig.slash_n("start", OPERATOR, n(1, None, None))).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(rig.run(rig.slash("update")).await.last_text(), PUBLIC_DENY_MESSAGE);
    let start = question(&rig.run(rig.slash_n("start", SUPER_ADMIN, n(1, None, None))).await);
    rig.run(rig.click(&start, true, SUPER_ADMIN)).await;
    assert_eq!(rig.actions.done().last().unwrap(), "start 1");
    let update = question(&rig.run(rig.slash_by("update", SUPER_ADMIN)).await);
    rig.run(rig.click(&update, true, SUPER_ADMIN)).await;
    assert_eq!(rig.actions.done().last().unwrap(), "update");
}

#[tokio::test]
async fn restart_and_stop_buttons_ask_for_the_warning_time() {
    let menus = Rig::new(all_on(None));
    let delay_menu = menus.run(menus.action(BotCommand::RestartNow, 0)).await;
    let Some(BotQuestion::Select { nonce, choices, .. }) = delay_menu.last().question else { panic!("menu") };
    assert!(menus.actions.executed() == 0 && delay_menu.last_text().contains("Server Exiled Lands"));
    assert_eq!(
        choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(),
        ["0", "1", "5", "10", "15", "30", "60", "120"]
    );
    assert!(
        choices[0].label == "Sofort"
            && choices[1].label == "1 Min"
            && choices[6].label == "1 Std"
            && choices[7].label == "2 Std"
    );
    let picked = menus.run(menus.select(&nonce, "10")).await;
    let window = picked.modals()[0].clone();
    assert!(
        picked.replies().is_empty() && window.title == "Neustart (10 Min) – Grund" && menus.actions.executed() == 0
    );
    let restarted = menus.run(menus.modal(&window.nonce, Some("Mod-Update einspielen"))).await;
    assert_eq!(menus.actions.done().last().unwrap(), "restart 0 10 Mod-Update einspielen");
    assert!(restarted.replies()[0].0 && restarted.last().question.is_none());
    assert_eq!(restarted.last_text(), "Neustart von Server Exiled Lands gestartet.");
    let notes = menus.client.note_texts();
    assert!(notes.iter().any(|t| t.starts_with(
        "✅ Erledigt: Server neu starten: Server Exiled Lands (Instanz 0), Vorwarnung 10 Min, Grund: Mod-Update einspielen"
    )));
    assert!(notes.iter().any(|t| t.starts_with("👍 <@") && t.contains("bestätigt: Server neu starten")));

    let stop_menu = menus.run(menus.action(BotCommand::Stop, 1)).await;
    let Some(BotQuestion::Select { nonce, choices, .. }) = stop_menu.last().question else { panic!("menu") };
    assert_eq!(choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>(), ["0", "1", "5", "10", "15", "30", "60"]);
    let immediate = menus.run(menus.select(&nonce, "0")).await.modals()[0].clone();
    assert_eq!(immediate.title, "Stopp (Sofort) – Grund");
    menus.run(menus.modal(&immediate.nonce, None)).await;
    assert_eq!(menus.actions.done().last().unwrap(), "stop 1 0 ");

    let before = menus.actions.executed();
    for wrong in ["120", "7", "-1", "", "1e1", "0 ", "٣"] {
        let menu = select_nonce(&menus.run(menus.action(BotCommand::Stop, 0)).await);
        let refused = menus.run(menus.select(&menu, wrong)).await;
        assert!(
            refused.last_text() == DE.invalid_input && refused.replies()[0].0 && refused.modals().is_empty(),
            "{wrong:?}"
        );
    }
    assert_eq!(menus.actions.executed(), before);
    let menu = select_nonce(&menus.run(menus.action(BotCommand::Stop, 0)).await);
    assert_eq!(menus.run(menus.select_by(&menu, "5", STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    assert_eq!(menus.run(menus.select_by(&menu, "5", SUPER_ADMIN)).await.last_text(), DE.expired);
    let menu = select_nonce(&menus.run(menus.action(BotCommand::Stop, 0)).await);
    assert_eq!(menus.run_after(menus.select(&menu, "5"), 200.0).await.last_text(), DE.expired);

    let stop_rig = Rig::new(all_on(None));
    let menu = select_nonce(&stop_rig.run(stop_rig.action(BotCommand::Stop, 0)).await);
    let window = stop_rig.run(stop_rig.select(&menu, "5")).await.modals()[0].clone();
    stop_rig.run(stop_rig.modal(&window.nonce, Some("Wartung \"; calc | &"))).await;
    assert_eq!(stop_rig.actions.done().last().unwrap(), "stop 0 5 Wartung calc");

    // The menu does not use up the limit of critical actions, the entry of the reason does.
    let limited = Rig::new(all_on(Some(3)));
    for _ in 0..5 {
        let menu = select_nonce(&limited.run(limited.action(BotCommand::Stop, 0)).await);
        assert_eq!(limited.run(limited.select(&menu, "5")).await.modals().len(), 1);
    }
    for _ in 0..3 {
        let menu = select_nonce(&limited.run(limited.action(BotCommand::Stop, 0)).await);
        let window = limited.run(limited.select(&menu, "1")).await.modals()[0].clone();
        limited.run(limited.modal(&window.nonce, Some(""))).await;
    }
    assert_eq!(limited.actions.executed(), 3);
    assert_eq!(limited.run(limited.action(BotCommand::Stop, 0)).await.last_text(), DE.critical_limit);

    let no_menu = Rig::new(config(|_| {}));
    assert!(
        no_menu.run(no_menu.action(BotCommand::Stop, 0)).await.last_text() == PUBLIC_DENY_MESSAGE
            && no_menu.pending.count() == 0
    );
    let super_menu = select_nonce(&no_menu.run(no_menu.action_by(BotCommand::Stop, 0, SUPER_ADMIN)).await);
    let forged = no_menu.run(no_menu.select_by(&super_menu, "120", SUPER_ADMIN)).await;
    assert!(
        forged.last_text() == DE.invalid_input && no_menu.actions.executed() == 0,
        "A stop does not take two hours"
    );
}

#[tokio::test]
async fn the_update_check_installs_nothing() {
    let checking = Rig::new(config(|_| {}));
    let found = checking.run(checking.slash("updatecheck")).await;
    assert!(checking.actions.done().last().unwrap() == "checkupdates" && found.last().question.is_none());
    assert_eq!(
        found.last_text(),
        "Update-Prüfung fertig. Mod-Updates: 0. Server-Version: aktuell. Es wurde nichts installiert."
    );
    checking.actions.set_result(BotActionResult {
        updates: Some(BotUpdateInfo { outdated_mods: 2, server_update: true }),
        ..BotActionResult::new(BotActionOutcome::Done)
    });
    assert_eq!(
        checking.run(checking.action(BotCommand::CheckUpdates, 1)).await.last_text(),
        "Update-Prüfung fertig. Mod-Updates: 2. Server-Version: neue Version verfügbar. Es wurde nichts installiert."
    );
    checking.actions.set_result(BotActionResult::new(BotActionOutcome::Busy));
    assert_eq!(checking.run(checking.slash("updatecheck")).await.last_text(), DE.busy);
    checking.actions.set_result(BotActionResult::failed("Steam did not answer"));
    assert_eq!(checking.run(checking.slash("updatecheck")).await.last_text(), DE.failed);
    assert!(checking.actions.done().iter().all(|x| x == "checkupdates") && checking.actions.done().len() == 4);
    assert_eq!(checking.run(checking.slash_by("updatecheck", STRANGER)).await.last_text(), PUBLIC_DENY_MESSAGE);
    let off = Rig::new(config(|c| c.set_enabled(BotCommand::CheckUpdates, false)));
    assert!(off.run(off.slash("updatecheck")).await.last_text() == PUBLIC_DENY_MESSAGE && off.actions.executed() == 0);
    assert!(off.run(off.slash_by("updatecheck", SUPER_ADMIN)).await.last_text().starts_with("Update-Prüfung fertig"));
}

#[tokio::test]
async fn only_the_managed_servers_under_their_names() {
    let chosen = Rig::new(config(|c| {
        for command in BotCommand::ALL {
            c.set_enabled(command, true);
        }
        c.managed_instances = Some(vec![1]);
    }));
    let shown = chosen.run(chosen.slash("status")).await.last().embeds.unwrap();
    assert!(shown.len() == 1 && shown[0].title == "Siptah · Instanz 1");
    assert_eq!(chosen.run(chosen.slash_n("status", OPERATOR, n(0, None, None))).await.last_text(), DE.unknown_server);
    for path in ["stop", "restart now", "start", "restart postpone", "restart resume", "restart cancel"] {
        let minutes = (path == "restart postpone").then_some(30);
        assert_eq!(
            chosen.run(chosen.slash_n(path, SUPER_ADMIN, n(0, minutes, None))).await.last_text(),
            DE.unknown_server,
            "{path}"
        );
    }
    assert_eq!(chosen.run(chosen.action(BotCommand::Stop, 0)).await.last_text(), DE.unknown_server);
    assert_eq!(chosen.run(chosen.action_by(BotCommand::Start, 0, SUPER_ADMIN)).await.last_text(), DE.unknown_server);
    assert_eq!(chosen.actions.executed(), 0);
    let named = chosen.run(chosen.slash_n("stop", OPERATOR, n(1, None, None))).await;
    assert!(named.last_text().contains("Server Siptah stoppen"));
    let done = chosen.run(chosen.click(&question(&named), true, OPERATOR)).await;
    assert!(
        chosen.actions.done().last().unwrap() == "stop 1 5 "
            && done.last_text() == "Stopp von Server Siptah gestartet."
    );
    assert!(chosen.run(chosen.action(BotCommand::RestartNow, 1)).await.last_text().contains("Siptah"));
    assert!(
        chosen.client.note_texts().iter().any(|t| t.contains("✅ Erledigt: Server stoppen: Server Siptah (Instanz 1)"))
    );
    let unnamed = Rig::new(config(|c| c.managed_instances = Some(vec![0, 1])));
    let titles: Vec<String> =
        unnamed.run(unnamed.slash("status")).await.last().embeds.unwrap().into_iter().map(|e| e.title).collect();
    assert_eq!(titles, ["Exiled Lands · Instanz 0", "Siptah · Instanz 1"]);
    let all = Rig::new(config(|_| {}));
    assert_eq!(all.run(all.slash("status")).await.last().embeds.unwrap().len(), 2);
    let none = Rig::new(config(|c| c.managed_instances = Some(vec![])));
    assert_eq!(none.run(none.slash("status")).await.last_text(), DE.no_servers);
}

#[tokio::test]
async fn critical_limit_per_server_and_cancel_uses_none() {
    let rig = Rig::new(all_on(Some(3)));
    for _ in 0..3 {
        let q = question(&rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await);
        rig.run(rig.click(&q, true, OPERATOR)).await;
    }
    assert_eq!(rig.actions.executed(), 3);
    let fourth = rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await;
    assert!(fourth.last_text() == DE.critical_limit && rig.pending.count() == 0);
    assert!(matches!(
        rig.run(rig.slash_n("stop", OPERATOR, n(1, None, None))).await.last().question,
        Some(BotQuestion::Confirm { .. })
    ));
    let rig = Rig::new(all_on(None));
    for _ in 0..5 {
        let q = question(&rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await);
        rig.run(rig.click(&q, false, OPERATOR)).await;
    }
    assert!(matches!(
        rig.run(rig.slash_n("stop", OPERATOR, n(0, None, None))).await.last().question,
        Some(BotQuestion::Confirm { .. })
    ));
}

#[tokio::test]
async fn the_admin_channel_command() {
    let rig = Rig::new(config(|_| {}));
    let elsewhere = |i: BotInteraction| BotInteraction { channel_id: Some(OTHER_CHANNEL), ..i };
    assert_eq!(rig.run(elsewhere(rig.slash("bot channel set"))).await.last_text(), PUBLIC_DENY_MESSAGE);
    let ask = rig.run(elsewhere(rig.slash_by("bot channel set", SUPER_ADMIN))).await;
    assert!(matches!(ask.last().question, Some(BotQuestion::Confirm { .. })));
    let from_old = rig.run(rig.click(&question(&ask), true, SUPER_ADMIN)).await;
    assert!(from_old.last_text() == PUBLIC_DENY_MESSAGE && rig.settings.set_channels.lock().unwrap().is_empty());
    let ask = rig.run(elsewhere(rig.slash_by("bot channel set", SUPER_ADMIN))).await;
    let done = rig.run(elsewhere(rig.click(&question(&ask), true, SUPER_ADMIN))).await;
    assert!(*rig.settings.set_channels.lock().unwrap() == [OTHER_CHANNEL] && done.last_text() == DE.done_channel);
    assert!(
        rig.client.note_texts().iter().any(|t| t.starts_with("✅ Erledigt: Admin-Kanal festlegen")
            && t.contains("dieser Kanal ist jetzt der Admin-Kanal"))
    );
    assert!(
        rig.audit
            .recent()
            .iter()
            .any(|x| x.command == Some(BotCommand::SetChannel) && x.result == BotAuditResult::Executed)
    );

    // Cancelling or an expired question is no refusal, even from outside the admin channel.
    let rig = Rig::new(config(|_| {}));
    for _ in 0..7 {
        let q = question(&rig.run(elsewhere(rig.slash_by("bot channel set", SUPER_ADMIN))).await);
        assert_eq!(rig.run(elsewhere(rig.click(&q, false, SUPER_ADMIN))).await.last_text(), DE.cancelled);
    }
    assert!(!rig.audit.recent().iter().any(|x| x.result == BotAuditResult::LockedOut));
    assert_eq!(rig.run(rig.slash_by("status", SUPER_ADMIN)).await.last().embeds.unwrap().len(), 2);
    for _ in 0..8 {
        let expired = rig.run(rig.button_by(&custom_id::for_confirm("AAAAAAAAAAAAAAAAAAAAAA"), STRANGER)).await;
        assert!(expired.replies().len() == 1 && expired.last_text() == PUBLIC_DENY_MESSAGE);
    }
    assert!(!rig.audit.recent().iter().any(|x| x.result == BotAuditResult::LockedOut && x.user_id == STRANGER));

    // The minutes menu only works in the channel it was shown in.
    let rig = Rig::new(config(|c| c.allowed_channel_ids.clear()));
    let menu = select_nonce(&rig.run(rig.action(BotCommand::Postpone, 1)).await);
    let answered = rig.run(elsewhere(rig.select(&menu, "30"))).await;
    assert!(answered.last_text() == DE.invalid_input && answered.modals().is_empty() && rig.actions.executed() == 0);
}

#[tokio::test]
async fn the_longest_postponement() {
    let rig = Rig::new(config(|_| {}));
    let postpone = |minutes, instance| rig.slash_n("restart postpone", OPERATOR, n(instance, Some(minutes), None));
    assert_eq!(rig.run(postpone(360, 0)).await.last_text(), "Verschoben um 6 Std.");
    let shorter = rig.run(postpone(360, 0)).await;
    assert!(
        shorter.last_text().starts_with("Verschoben um 5 Std 59 Min")
            && rig.actions.done().last().unwrap().starts_with("postpone 0 359")
    );
    rig.run(rig.slash_n("restart resume", OPERATOR, n(0, None, None))).await;
    let used = rig.run_after(postpone(30, 0), (359 * 60 + 30) as f64).await;
    assert!(used.last_text() == DE.postpone_limit && !rig.actions.done().last().unwrap().starts_with("postpone 0 30"));
    rig.actions.update_status(0, |s| s.started = Some(Utc.with_ymd_and_hms(2026, 10, 24, 1, 0, 0).unwrap()));
    assert_eq!(
        rig.run(postpone(360, 0)).await.last_text(),
        "Verschoben um 6 Std.",
        "After the restart a new chain starts"
    );
    assert_eq!(rig.run(postpone(360, 1)).await.last_text(), "Verschoben um 6 Std.", "Every server has its own budget");

    // A pending stop moves back from its end: the time left counts against the chain too.
    let rig = Rig::new(config(|_| {}));
    let stop_end = rig.clock.now() + TimeDelta::minutes(30);
    rig.actions.update_status(0, |s| {
        s.pending = BotPendingAction::Stop;
        s.pending_at = Some(stop_end);
        s.countdown = true;
    });
    let moved = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None))).await;
    assert!(
        rig.actions.done().last().unwrap().starts_with("postpone 0 330")
            && moved.last_text().starts_with("Verschoben um 5 Std 30 Min")
    );
    rig.actions.update_status(0, |s| s.pending_at = Some(stop_end + TimeDelta::minutes(330)));
    let again = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None))).await;
    assert!(again.last_text() == DE.postpone_limit && rig.actions.done().last().unwrap().starts_with("postpone 0 330"));

    let rig = Rig::new(config(|_| {}));
    let end = rig.clock.now() + TimeDelta::minutes(120);
    rig.actions.update_status(0, |s| {
        s.pending = BotPendingAction::Restart;
        s.pending_at = Some(end);
        s.countdown = true;
    });
    let moved = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None))).await;
    assert!(
        rig.actions.done().last().unwrap().starts_with("postpone 0 240")
            && moved.last_text().starts_with("Verschoben um 4 Std")
    );
    let rig = Rig::new(config(|_| {}));
    let (at, until) = (rig.clock.now() + TimeDelta::minutes(150), rig.clock.now() + TimeDelta::minutes(145));
    rig.actions.update_status(0, |s| {
        s.pending = BotPendingAction::Restart;
        s.pending_at = Some(at);
        s.paused_until = Some(until);
    });
    rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None))).await;
    assert!(rig.actions.done().last().unwrap().starts_with("postpone 0 215"), "{:?}", rig.actions.done());

    // A refused postponement used none of the budget; an idle chain starts again.
    let rig = Rig::new(config(|_| {}));
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::Busy));
    assert_eq!(rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None))).await.last_text(), DE.busy);
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::Done));
    assert_eq!(
        rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None))).await.last_text(),
        "Verschoben um 6 Std."
    );
    let rig = Rig::new(config(|_| {}));
    rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(60), None))).await;
    let fresh = rig.run_after(rig.slash_n("restart postpone", OPERATOR, n(0, Some(360), None)), (91 * 60) as f64).await;
    assert_eq!(fresh.last_text(), "Verschoben um 6 Std.");
    let _ = BotPostponeBudget::new();
}

#[tokio::test]
async fn cancelling_an_automatic_countdown_holds_and_counts() {
    let rig = Rig::new(config(|_| {}));
    let automatic = |rig: &Rig| {
        let at = rig.clock.now() + TimeDelta::minutes(10);
        rig.actions.update_status(0, |s| {
            s.pending = BotPendingAction::Restart;
            s.pending_at = Some(at);
            s.countdown = true;
            s.automatic = true;
        });
    };
    automatic(&rig);
    rig.actions.set_result(BotActionResult::with_detail(BotActionOutcome::Done, "hold=30"));
    let held = rig.run(rig.action(BotCommand::Cancel, 0)).await;
    assert_eq!(held.last_text(), format_template(DE.countdown_cancelled_held, &[&DE.format_minutes(30)]));
    let mut cancels = 1;
    let mut refused = false;
    for _ in 0..20 {
        let pressed = rig.run_after(rig.action(BotCommand::Cancel, 0), (29 * 60) as f64).await;
        if pressed.last_text() == DE.postpone_limit {
            refused = true;
            break;
        }
        cancels += 1;
    }
    let done = rig.actions.done().iter().filter(|x| *x == "cancel 0").count();
    assert!(refused && cancels == 12 && done == 12, "{cancels} cancels, {done} done");
    rig.actions.update_status(0, |s| s.automatic = false);
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::Done));
    assert_eq!(rig.run(rig.action(BotCommand::Cancel, 0)).await.last_text(), DE.countdown_cancelled);
    let rig = Rig::new(config(|_| {}));
    automatic(&rig);
    rig.actions.set_result(BotActionResult::new(BotActionOutcome::Busy));
    rig.run(rig.action(BotCommand::Cancel, 0)).await;
    rig.actions.set_result(BotActionResult::with_detail(BotActionOutcome::Done, "hold=30"));
    assert!(rig.run_after(rig.action(BotCommand::Cancel, 0), 10.0).await.last_text().starts_with("Abgebrochen"));
}

#[tokio::test]
async fn english_slow_actions_duplicates_and_broken_answers() {
    let rig = Rig::new(config(|c| c.language = "en".into()));
    assert_eq!(rig.run(rig.slash_by("status", STRANGER)).await.last_text(), "No permission.");
    assert_eq!(
        rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(90), None))).await.last_text(),
        "Postponed by 1 h 30 min."
    );

    let rig = Rig::with_timeout(config(|_| {}), Duration::from_millis(150));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let hold = gate.clone();
    rig.actions.set_hook(Some(Arc::new(move || {
        let hold = hold.clone();
        Box::pin(async move {
            let _ = hold.acquire().await;
            BotActionResult::new(BotActionOutcome::Done)
        })
    })));
    let slow = rig.run(rig.slash_n("restart postpone", OPERATOR, n(0, Some(30), None))).await;
    assert!(slow.last_text() == DE.running && rig.denied("running"));
    gate.add_permits(1);
    for _ in 0..100 {
        if rig.audit.recent().iter().any(|x| x.detail.starts_with("finished")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(rig.audit.recent().iter().any(|x| x.detail.starts_with("finished Done")), "its end is logged later");

    let rig = Rig::new(config(|_| {}));
    let duplicate = rig.slash("status");
    rig.run(duplicate.clone()).await;
    assert!(rig.run(duplicate).await.replies().is_empty(), "The same interaction is handled once");
    let broken = FakeResponder { throws: true, ..Default::default() };
    rig.clock.advance_seconds(4.0);
    rig.handler.handle(&rig.slash("status"), &broken, &CancellationToken::new()).await;
    assert!(broken.replies().is_empty(), "A responder that fails does not fail the handler");
    let _ = Mutex::new(());
}
