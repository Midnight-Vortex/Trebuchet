//! The status board and the audit channel feed (port of `BoardChecksAsync` and `FeedChecksAsync` of
//! `BotInteractionHandlerChecks.cs`).

use crate::audit::{BotAuditEntry, BotAuditLog, BotAuditResult};
use crate::audit_feed::{AUDIT_QUEUE_LIMIT, BotAuditChannelFeed};
use crate::board::{BoardTimings, BotStatusBoard, StateNotes};
use crate::command::BotCommand;
use crate::fakes::*;
use crate::handler_tests::{AUDIT_CHANNEL, config, policy};
use crate::policy::tests::{CHANNEL, GUILD, OPERATOR, OTHER_CHANNEL};
use crate::status_message::{BLUE, BotPendingAction, BotServerState, BotServerStatus, GREEN, YELLOW};
use crate::texts::BotTexts;
use crate::webhook::ANY_SERVER;
use chrono::{TimeDelta, Utc};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn status(
    instance: i32,
    name: &str,
    state: BotServerState,
    players: i32,
    started: Option<crate::util::UtcTime>,
) -> BotServerStatus {
    BotServerStatus::new(instance, name, state, players, 40, started, BotPendingAction::None, None, None)
}

fn board(
    actions: &Arc<FakeActions>,
    channel: &Arc<FakeChannel>,
    settings: &Arc<FakeSettings>,
    clock: &TestClock,
) -> BotStatusBoard {
    BotStatusBoard::new(
        actions.clone(),
        channel.clone(),
        settings.clone(),
        clock.clock(),
        BoardTimings::default(),
        None,
    )
}

async fn refresh(board: &BotStatusBoard) -> TimeDelta {
    board.refresh(&CancellationToken::new(), false).await
}

async fn force(board: &BotStatusBoard) -> TimeDelta {
    board.refresh(&CancellationToken::new(), true).await
}

#[tokio::test]
async fn the_board_posts_once_and_edits_on_change() {
    let clock = TestClock::start();
    let actions = FakeActions::with(vec![
        status(0, "Exiled Lands", BotServerState::Online, 12, Some(clock.now() - TimeDelta::hours(4))),
        status(1, "Siptah", BotServerState::Stopped, 0, None),
    ]);
    let settings = FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL);
    let channel = Arc::new(FakeChannel::default());
    let board = board(&actions, &channel, &settings, &clock);
    refresh(&board).await;
    let posts = channel.posts();
    assert!(posts.len() == 2 && posts.iter().all(|p| p.0 == CHANNEL) && settings.ids.lock().unwrap().len() == 2);
    assert!(posts[0].2.title.contains("Exiled Lands") && posts[0].2.color == GREEN);
    refresh(&board).await;
    assert!(channel.posts().len() == 2 && channel.edits().is_empty(), "Nothing is written when nothing changed");

    let at = clock.now() + TimeDelta::minutes(10);
    actions.update_status(0, |s| {
        s.pending = BotPendingAction::Restart;
        s.pending_at = Some(at);
    });
    clock.advance_seconds(1.0);
    let soon = refresh(&board).await;
    assert!(
        channel.edits().is_empty() && soon <= TimeDelta::seconds(2),
        "waits for the minimum time between edits: {soon}"
    );
    clock.advance_seconds(1.5);
    refresh(&board).await;
    assert_eq!(channel.edits().len(), 1);
    clock.advance_seconds(10.0);
    refresh(&board).await;
    let edits = channel.edits();
    assert!(edits.len() == 1 && edits[0].1 == settings.id(0) && edits[0].2.color == YELLOW);
    assert!(edits[0].2.buttons.iter().any(|b| b.label == "Neustart verschieben"));
    force(&board).await;
    assert_eq!(channel.edits().len(), 3, "A forced refresh writes every message again");

    let old = settings.id(1);
    channel.existing.lock().unwrap().remove(&(CHANNEL, old));
    let now = clock.now();
    actions.update_status(1, |s| {
        s.state = BotServerState::Online;
        s.started = Some(now);
    });
    clock.advance_seconds(10.0);
    refresh(&board).await;
    assert!(channel.posts().len() == 3 && settings.id(1) != old, "A deleted message is posted again");

    board.reset();
    clock.advance_seconds(10.0);
    let before = channel.edits().len();
    refresh(&board).await;
    assert!(
        channel.posts().len() == 3 && channel.edits().len() == before + 2,
        "After a reset the messages are edited, not posted twice"
    );
    assert!(channel.edits().last().unwrap().2.buttons.iter().any(|b| b.command == BotCommand::Stop));
    settings.set_policy(Some(policy(&config(|c| {
        c.set_enabled(BotCommand::Stop, true);
        c.set_enabled(BotCommand::RestartNow, true);
    }))));
    clock.advance_seconds(10.0);
    let before = channel.edits().len();
    refresh(&board).await;
    assert_eq!(channel.edits().len(), before, "Switching a command on or off does not change the buttons");

    let (posts, edits) = (channel.posts().len(), channel.edits().len());
    settings.admin_channel.store(OTHER_CHANNEL, std::sync::atomic::Ordering::SeqCst);
    clock.advance_seconds(10.0);
    refresh(&board).await;
    assert!(
        channel.posts().len() == posts + 2
            && channel.posts().last().unwrap().0 == OTHER_CHANNEL
            && channel.edits().len() == edits
    );

    let quiet = Arc::new(FakeChannel::default());
    refresh(&self::board(&actions, &quiet, &FakeSettings::new(Some(policy(&config(|_| {}))), 0), &clock)).await;
    refresh(&self::board(&actions, &quiet, &FakeSettings::new(None, CHANNEL), &clock)).await;
    assert!(quiet.posts().is_empty(), "No admin channel or no valid policy: nothing is posted");

    // An edit that fails for another reason than "gone" does not post a duplicate and is tried again.
    let flaky = Arc::new(FakeChannel::default());
    let flaky_board = self::board(&actions, &flaky, &FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL), &clock);
    refresh(&flaky_board).await;
    *flaky.fail_edits.lock().unwrap() = true;
    actions.update_status(0, |s| s.players = 20);
    actions.update_status(1, |s| s.players = 5);
    clock.advance_seconds(10.0);
    refresh(&flaky_board).await;
    assert!(flaky.posts().len() == 2 && flaky.edits().is_empty());
    *flaky.fail_edits.lock().unwrap() = false;
    clock.advance_seconds(10.0);
    refresh(&flaky_board).await;
    assert_eq!(flaky.posts().len(), 2);

    let failing = Arc::new(FakeChannel::default());
    *failing.throw_on_post.lock().unwrap() = true;
    let failing_board =
        self::board(&actions, &failing, &FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL), &clock);
    refresh(&failing_board).await;
    *failing.throw_on_post.lock().unwrap() = false;
    refresh(&failing_board).await;
    assert!(failing.posts().is_empty(), "After a failure the board waits before it tries again");
    clock.advance_seconds(40.0);
    refresh(&failing_board).await;
    assert_eq!(failing.posts().len(), 2);

    let denied = Arc::new(FakeChannel::default());
    *denied.refuse_posts.lock().unwrap() = true;
    let denied_board =
        self::board(&actions, &denied, &FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL), &clock);
    for _ in 0..12 {
        clock.advance_seconds(10.0);
        refresh(&denied_board).await;
    }
    let attempts = denied.post_attempts.load(std::sync::atomic::Ordering::SeqCst);
    assert!((2..=8).contains(&attempts), "A refused post is not retried every refresh ({attempts})");
}

#[tokio::test]
async fn the_regular_check_and_busy_servers() {
    let beat = TestClock::start();
    let actions = FakeActions::with(vec![
        status(0, "Exiled Lands", BotServerState::Online, 12, Some(beat.now() - TimeDelta::hours(4))),
        status(1, "Siptah", BotServerState::Online, 3, Some(beat.now() - TimeDelta::hours(2))),
    ]);
    let settings = FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL);
    let channel = Arc::new(FakeChannel::default());
    let board = board(&actions, &channel, &settings, &beat);
    let first = refresh(&board).await;
    assert!(
        channel.posts().len() == 2
            && first == TimeDelta::minutes(5)
            && channel.posts()[0].2.updated == Some(beat.now())
    );
    beat.advance(TimeDelta::minutes(2));
    let second = refresh(&board).await;
    assert!(channel.edits().is_empty() && second == TimeDelta::minutes(3));
    beat.advance(TimeDelta::minutes(3));
    refresh(&board).await;
    assert!(channel.edits().len() == 2 && channel.edits().iter().all(|e| e.2.updated == Some(beat.now())));
    channel.existing.lock().unwrap().remove(&(CHANNEL, settings.id(0)));
    beat.advance(TimeDelta::minutes(5));
    refresh(&board).await;
    assert!(
        channel.posts().len() == 3 && channel.edits().len() == 3,
        "A deleted message is noticed by the regular check"
    );

    actions.update_status(0, |s| s.state = BotServerState::Stopping);
    beat.advance_seconds(30.0);
    let stopping = refresh(&board).await;
    let last = channel.edits().last().unwrap().2.clone();
    assert!(
        stopping == board.timings().settle_time
            && last.buttons[0].command == BotCommand::Start
            && last.buttons[0].disabled
    );
    actions.update_status(0, |s| {
        s.state = BotServerState::Stopped;
        s.started = None;
        s.players = 0;
    });
    beat.advance_seconds(1.0);
    let too_soon = refresh(&board).await;
    let edits_now = channel.edits().len();
    assert_eq!(too_soon, TimeDelta::seconds(1));
    beat.advance_seconds(1.0);
    refresh(&board).await;
    let last = channel.edits().last().unwrap().2.clone();
    assert!(
        channel.edits().len() == edits_now + 1
            && last.buttons[0].command == BotCommand::Start
            && !last.buttons[0].disabled
    );
    *channel.fail_edits.lock().unwrap() = true;
    actions.update_status(1, |s| s.players = 9);
    beat.advance(TimeDelta::minutes(1));
    let failed = refresh(&board).await;
    assert!(failed <= TimeDelta::minutes(10) && failed >= TimeDelta::seconds(1));
    actions.statuses.lock().unwrap().clear();
    assert_eq!(force(&board).await, TimeDelta::seconds(15), "No answer from the launcher is asked again soon");
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    board.refresh(&cancelled, true).await;
}

#[tokio::test]
async fn a_state_change_is_told_once_by_name() {
    let told = TestClock::start();
    let actions = FakeActions::with(vec![status(
        0,
        "Exiled Lands",
        BotServerState::Online,
        12,
        Some(told.now() - TimeDelta::hours(4)),
    )]);
    let notes = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = notes.clone();
    let notes_fn: StateNotes = Arc::new(move |s: &BotServerStatus, before| {
        sink.lock().unwrap().push(format!("{}: {before} -> {}", s.name, s.state))
    });
    let board = BotStatusBoard::new(
        actions.clone(),
        Arc::new(FakeChannel::default()),
        FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL),
        told.clock(),
        BoardTimings::default(),
        Some(notes_fn),
    );
    refresh(&board).await;
    assert!(
        notes.lock().unwrap().is_empty()
            && board.name_of(0).as_deref() == Some("Exiled Lands")
            && board.name_of(5).is_none()
    );
    actions.update_status(0, |s| s.state = BotServerState::Stopping);
    told.advance_seconds(10.0);
    let undecided = refresh(&board).await;
    assert!(notes.lock().unwrap().is_empty() && undecided <= board.timings().settle_time);
    refresh(&board).await;
    told.advance_seconds(15.0);
    refresh(&board).await;
    refresh(&board).await;
    assert_eq!(*notes.lock().unwrap(), ["Exiled Lands: Online -> Stopping"]);
    actions.update_status(0, |s| {
        s.state = BotServerState::Stopped;
        s.name = "Haupt-Server".into();
    });
    told.advance_seconds(2.0);
    refresh(&board).await;
    actions.update_status(0, |s| s.state = BotServerState::Stopping);
    told.advance_seconds(1.0);
    refresh(&board).await;
    told.advance_seconds(30.0);
    refresh(&board).await;
    assert_eq!(notes.lock().unwrap().len(), 1, "A flicker is not told");
    actions.update_status(0, |s| s.state = BotServerState::Stopped);
    told.advance_seconds(3.0);
    refresh(&board).await;
    told.advance_seconds(12.0);
    refresh(&board).await;
    assert_eq!(*notes.lock().unwrap(), ["Exiled Lands: Online -> Stopping", "Haupt-Server: Stopping -> Stopped"]);
    assert_eq!(board.name_of(0).as_deref(), Some("Haupt-Server"));
    actions.update_status(0, |s| s.state = BotServerState::Starting);
    told.advance_seconds(20.0);
    refresh(&board).await;
    told.advance(board.timings().settle_time);
    assert!(refresh(&board).await == board.timings().busy_interval && notes.lock().unwrap().len() == 3);
}

#[tokio::test]
async fn unmanaged_servers_get_a_note_once() {
    let picked = TestClock::start();
    let actions = FakeActions::with(vec![
        status(0, "Exiled Lands", BotServerState::Online, 12, Some(picked.now() - TimeDelta::hours(4))),
        status(1, "Siptah", BotServerState::Online, 3, Some(picked.now() - TimeDelta::hours(2))),
    ]);
    let settings = FakeSettings::new(Some(policy(&config(|_| {}))), CHANNEL);
    let channel = Arc::new(FakeChannel::default());
    let board = board(&actions, &channel, &settings, &picked);
    refresh(&board).await;
    let second = settings.id(1);
    settings.set_policy(Some(policy(&config(|c| c.managed_instances = Some(vec![0])))));
    actions.update_status(0, |s| s.name = "Haupt-Server".into());
    picked.advance_seconds(10.0);
    force(&board).await;
    let edits = channel.edits();
    assert!(edits.iter().any(|e| e.1 == settings.id(0) && e.2.title == "Haupt-Server · Instanz 0"));
    assert!(
        edits
            .iter()
            .any(|e| e.1 == second && e.2.buttons.is_empty() && e.2.title == BotTexts::GERMAN.not_managed_title)
    );
    assert!(settings.id(1) == 0 && channel.posts().len() == 2);
    let after = channel.edits().len();
    picked.advance_seconds(10.0);
    force(&board).await;
    assert!(channel.edits().len() == after + 1 && channel.posts().len() == 2, "The note is written once");
    settings.set_policy(Some(policy(&config(|c| c.managed_instances = Some(vec![0, 1])))));
    picked.advance_seconds(10.0);
    refresh(&board).await;
    assert!(channel.posts().len() == 3 && settings.id(1) != 0 && settings.id(1) != second);
    let _ = BLUE;
}

fn entry(result: BotAuditResult, parameters: &str, detail: &str, command: Option<BotCommand>) -> BotAuditEntry {
    BotAuditEntry {
        time: Utc::now(),
        result,
        user_id: OPERATOR,
        user_name: "Free <@999> text".into(),
        guild_id: GUILD,
        channel_id: CHANNEL,
        command,
        parameters: parameters.into(),
        detail: detail.into(),
    }
}

#[tokio::test]
async fn the_feed_tells_everything_in_plain_words() {
    let folder = tempfile::tempdir().unwrap();
    let audit = Arc::new(BotAuditLog::new(folder.path(), 200));
    let channel = Arc::new(FakeChannel::default());
    let settings = FakeSettings::new(Some(policy(&config(|_| {}))), 0);
    let source = settings.clone();
    let feed = BotAuditChannelFeed::new(
        audit.clone(),
        channel.clone(),
        Arc::new(move || source.policy.lock().unwrap().clone()),
        Arc::new(|i| (i == 0).then(|| "Hauptserver".to_string())),
        None,
        None,
        Duration::ZERO,
    );
    feed.start();
    let stop = Some(BotCommand::Stop);
    let status = Some(BotCommand::Status);
    for e in [
        entry(BotAuditResult::Allowed, "instance=0", "", stop),
        entry(BotAuditResult::Executed, "instance=0 minutes=1 step=Confirm", "Done under way", stop),
        entry(BotAuditResult::Failed, "instance=1", "Busy stopping", stop),
        entry(BotAuditResult::Denied, "", "MissingRole", status),
        entry(BotAuditResult::Throttled, "instance=0", "CriticalLimit", stop),
        entry(BotAuditResult::LockedOut, "", "too many refused requests", status),
        entry(BotAuditResult::Allowed, "instance=0 step=Cancel", "", stop),
        entry(BotAuditResult::Cancelled, "instance=0 step=Cancel", "", stop),
        entry(BotAuditResult::Allowed, "unknown", "", None),
    ] {
        audit.write(e);
    }
    assert!(feed.flush(Duration::from_secs(5)).await);
    let lines = channel.note_texts();
    let who = "<@200000000000000002>";
    assert!(lines.len() == 8 && channel.notes().iter().all(|n| n.0 == AUDIT_CHANNEL), "{lines:?}");
    assert_eq!(lines[0], format!("🔔 {who} fragt an: Server stoppen: Server Hauptserver (Instanz 0)"));
    assert_eq!(
        lines[1],
        format!(
            "✅ Erledigt: Server stoppen: Server Hauptserver (Instanz 0), Vorwarnung 1 Min – läuft jetzt (von {who})"
        )
    );
    assert_eq!(
        lines[2],
        format!(
            "❌ Hat nicht geklappt: Server stoppen: Server 1 – gerade nicht möglich, der Server wird gerade gestoppt (von {who})"
        )
    );
    assert_eq!(
        lines[3],
        format!("🚫 Abgelehnt: Status anzeigen (von {who}). Der genaue Grund steht im Protokoll auf dem Rechner.")
    );
    assert_eq!(
        lines[4],
        format!(
            "⏳ Gebremst: Server stoppen: Server Hauptserver (Instanz 0) – zu viele kritische Aktionen in kurzer Zeit (von {who})"
        )
    );
    assert_eq!(
        lines[5],
        format!("🔒 Gesperrt: {who} hat zu viele abgelehnte Anfragen gesendet und ist vorübergehend gesperrt.")
    );
    assert_eq!(lines[6], format!("↩️ Abgebrochen: Server stoppen: Server Hauptserver (Instanz 0) (von {who})"));
    assert_eq!(lines[7], format!("🔔 {who} fragt an: Unbekannte Anfrage"));
    assert!(
        lines.iter().all(|x| x.contains("<@") && !x.contains("Free") && !x.contains('\n') && !x.contains("instance="))
    );

    feed.post_connected();
    feed.post("two\nlines");
    feed.post("   ");
    feed.flush(Duration::from_secs(5)).await;
    let lines = channel.note_texts();
    assert!(lines.len() == 10 && lines[8] == "🟢 Der Discord-Bot ist verbunden." && lines[9] == "two lines");
    settings.set_policy(Some(policy(&config(|c| c.language = "en".into()))));
    assert_eq!(
        feed.format(&entry(BotAuditResult::Allowed, "instance=0", "", stop)),
        format!("🔔 {who} asks: Stop server: Server Hauptserver (instance 0)")
    );

    // No audit channel: nothing is queued or sent.
    settings.set_policy(Some(policy(&config(|c| c.audit_channel_id = 0))));
    audit.write(entry(BotAuditResult::Executed, "instance=0", "x", stop));
    feed.post("nobody listens");
    feed.flush(Duration::from_secs(5)).await;
    assert_eq!(channel.notes().len(), 10);
    settings.set_policy(None);
    feed.post("no policy");
    settings.set_policy(Some(policy(&config(|_| {}))));

    // A failing channel drops the line and goes on.
    *channel.throw_on_note.lock().unwrap() = true;
    audit.write(entry(BotAuditResult::Executed, "instance=0", "lost", stop));
    feed.flush(Duration::from_secs(5)).await;
    *channel.throw_on_note.lock().unwrap() = false;
    audit.write(entry(BotAuditResult::Executed, "instance=0", "kept", stop));
    feed.flush(Duration::from_secs(5)).await;
    let notes = channel.note_texts();
    assert!(notes.len() == 11 && notes.last().unwrap().contains("– kept (von"));

    // A burst while the channel is busy: bounded, the newest are kept.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    *channel.note_gate.lock().unwrap() = Some(gate.clone());
    for n in 1..=150 {
        feed.post(&format!("burst {n}"));
    }
    gate.add_permits(1000);
    feed.flush(Duration::from_secs(10)).await;
    let burst: Vec<String> = channel.note_texts().into_iter().filter(|t| t.starts_with("burst ")).collect();
    let newest: Vec<String> = burst.iter().skip(burst.len().saturating_sub(AUDIT_QUEUE_LIMIT)).cloned().collect();
    assert!(burst.len() <= AUDIT_QUEUE_LIMIT + 1);
    assert_eq!(newest, (51..=150).map(|n| format!("burst {n}")).collect::<Vec<_>>());
    *channel.note_gate.lock().unwrap() = None;

    // Spaced out.
    let slow = BotAuditChannelFeed::new(
        audit.clone(),
        Arc::new(FakeChannel::default()),
        Arc::new(|| Some(Arc::new(policy(&config(|_| {}))))),
        Arc::new(|_| None),
        None,
        None,
        Duration::from_millis(150),
    );
    slow.start();
    let watch = Instant::now();
    for text in ["one", "two", "three"] {
        slow.post(text);
    }
    slow.flush(Duration::from_secs(5)).await;
    assert!(watch.elapsed() >= Duration::from_millis(280), "{:?}", watch.elapsed());
    slow.dispose();

    // Ended: nothing more is sent.
    feed.dispose();
    feed.dispose();
    let before = channel.notes().len();
    audit.write(entry(BotAuditResult::Executed, "instance=0", "after the end", stop));
    feed.post("after the end");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(channel.notes().len(), before);
}

#[tokio::test]
async fn the_audit_webhook_comes_first_and_falls_back() {
    let folder = tempfile::tempdir().unwrap();
    let audit = Arc::new(BotAuditLog::new(folder.path(), 200));
    let channel = Arc::new(FakeChannel::default());
    let hooks = Arc::new(FakeWebhooks::default());
    let feed = BotAuditChannelFeed::new(
        audit,
        channel.clone(),
        Arc::new(|| {
            Some(Arc::new(policy(&config(|c| {
                c.audit_name = "Audit".into();
            }))))
        }),
        Arc::new(|_| None),
        Some(hooks.clone()),
        Some(Arc::new(|| {
            Some("https://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheChecks_9876543210".into())
        })),
        Duration::ZERO,
    );
    feed.start();
    feed.post("through the webhook");
    feed.flush(Duration::from_secs(5)).await;
    let sent = hooks.sent();
    assert!(
        sent.len() == 1
            && sent[0].1.username.as_deref() == Some("Audit")
            && sent[0].2 == GUILD
            && channel.notes().is_empty()
    );
    assert_ne!(sent[0].2, ANY_SERVER, "The audit webhook has to be on the server of the bot");
    *hooks.refuse.lock().unwrap() = true;
    feed.post("into the channel");
    feed.flush(Duration::from_secs(5)).await;
    assert_eq!(channel.note_texts(), ["into the channel"]);
    feed.dispose();
}
