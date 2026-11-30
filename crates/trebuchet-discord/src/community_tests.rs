//! The community log (port of `CommunityAsync`, `AutomaticAsync` and `PlanChangesAsync` of `CommunityLogChecks.cs`): what
//! the players read when a restart or stop is planned, begins, ends, is cancelled or postponed.

use crate::community_log::{BLUE, BUSY_INTERVAL, BotCommunityLog, CALM_INTERVAL, GREEN, ORANGE, RED};
use crate::config::DiscordBotConfig;
use crate::fakes::*;
use crate::handler_tests::policy;
use crate::launcher_bridge::{LauncherProcessState, LauncherServerStatus, to_bot_status};
use crate::policy::BotPolicy;
use crate::policy::tests::{CHANNEL, GUILD, OPERATOR};
use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use crate::texts::BotCommunityTexts;
use crate::util::UtcTime;
use crate::webhook::{ANY_SERVER, BotWebhookEmbed};
use chrono::{TimeDelta, TimeZone, Utc};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const URL: &str = "https://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheCommunityLog_42";

fn config(change: impl FnOnce(&mut DiscordBotConfig)) -> DiscordBotConfig {
    let mut config = DiscordBotConfig { guild_id: GUILD, super_admin_user_id: OPERATOR, ..Default::default() };
    config.add_role(300_000_000_000_000_003);
    config.set_admin_channel(CHANNEL).unwrap();
    change(&mut config);
    config
}

fn server(instance: i32, name: &str, state: BotServerState) -> BotServerStatus {
    BotServerStatus::new(instance, name, state, 0, 40, None, BotPendingAction::None, None, None)
}

fn planned(name: &str, pending: BotPendingAction, at: UtcTime) -> BotServerStatus {
    BotServerStatus { pending, pending_at: Some(at), ..server(0, name, BotServerState::Online) }
}

fn restarting(instance: i32, name: &str) -> BotServerStatus {
    BotServerStatus { restarting: true, ..server(instance, name, BotServerState::Stopping) }
}

struct Community {
    clock: TestClock,
    actions: Arc<FakeActions>,
    hooks: Arc<FakeWebhooks>,
    policy: Arc<Mutex<Option<Arc<BotPolicy>>>>,
    url: Arc<Mutex<Option<String>>>,
    log: Arc<BotCommunityLog>,
}

impl Community {
    fn new(config: DiscordBotConfig) -> Self {
        let clock = TestClock::at(Utc.with_ymd_and_hms(2026, 10, 24, 5, 0, 0).unwrap());
        let actions = FakeActions::with(vec![]);
        let hooks = Arc::new(FakeWebhooks::default());
        let policy_slot = Arc::new(Mutex::new(Some(Arc::new(policy(&config)))));
        let url = Arc::new(Mutex::new(Some(URL.to_string())));
        let (p, u) = (policy_slot.clone(), url.clone());
        let log = BotCommunityLog::new(
            actions.clone(),
            hooks.clone(),
            Arc::new(move || u.lock().unwrap().clone()),
            Arc::new(move || p.lock().unwrap().clone()),
            clock.clock(),
            Duration::ZERO,
        );
        log.start();
        log.set_webhook_cache_time(Duration::ZERO);
        Self { clock, actions, hooks, policy: policy_slot, url, log }
    }

    fn set(&self, statuses: Vec<BotServerStatus>) {
        self.actions.instance_count.store(statuses.len() as i32, std::sync::atomic::Ordering::SeqCst);
        *self.actions.statuses.lock().unwrap() = statuses;
    }

    async fn look(&self, advance_seconds: f64) -> TimeDelta {
        self.clock.advance_seconds(advance_seconds);
        let due = self.log.refresh(&CancellationToken::new()).await;
        self.log.flush(Duration::from_secs(5)).await;
        due
    }

    // Time passes the way it does for the bot: looked at when it asked for it, at the latest every five minutes.
    async fn until(&self, target: UtcTime) {
        while self.clock.now() < target {
            let wanted = self.log.refresh(&CancellationToken::new()).await;
            self.log.flush(Duration::from_secs(5)).await;
            let left = target - self.clock.now();
            self.clock.advance(wanted.min(left));
        }
    }

    fn posts(&self) -> Vec<BotWebhookEmbed> {
        self.hooks.sent().into_iter().filter_map(|s| s.1.embed).collect()
    }

    fn titles(&self) -> Vec<String> {
        self.hooks.titles()
    }
}

fn unix(time: UtcTime) -> i64 {
    time.timestamp()
}

#[tokio::test]
async fn what_the_players_read() {
    let c = Community::new(config(|c| {
        c.community_enabled = true;
        c.community_name = "Schatten und Licht Server".into();
        c.community_avatar_url = "https://example.org/logo.png".into();
    }));
    c.set(vec![server(0, "Exiled Lands", BotServerState::Online)]);
    assert!(c.look(0.0).await == CALM_INTERVAL && c.posts().is_empty(), "The first look says nothing");

    let restart_at = c.clock.now() + TimeDelta::minutes(33);
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, restart_at)]);
    let wait = c.look(0.0).await;
    assert!(
        c.posts().is_empty() && wait == TimeDelta::minutes(3),
        "Outside the lead time the next look is due when it begins: {wait}"
    );
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, c.clock.now() + TimeDelta::minutes(90))]);
    assert!(c.look(0.0).await == CALM_INTERVAL && c.posts().is_empty());
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, restart_at)]);

    let due = c.look(180.0).await;
    let told = c.posts();
    assert!(told.len() == 1 && told[0].title == "⏰ Der Server startet in 30 Minuten neu" && told[0].color == ORANGE);
    assert_eq!(told[0].timestamp, Some(c.clock.now()));
    assert_eq!(
        told[0].description,
        format!(
            "Bitte sucht euch rechtzeitig einen sicheren Ort und loggt euch aus.\nNeustart um <t:{0}:t> Uhr (<t:{0}:R>).",
            unix(restart_at)
        )
    );
    let sent = c.hooks.sent();
    assert!(
        sent[0].1.username.as_deref() == Some("Schatten und Licht Server")
            && sent[0].1.avatar_url.as_deref() == Some("https://example.org/logo.png")
    );
    assert!(sent[0].1.text.is_none() && sent[0].0 == URL && sent[0].2 == ANY_SERVER);
    assert_eq!(due, CALM_INTERVAL);
    c.look(120.0).await;
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, restart_at + TimeDelta::seconds(2))]);
    c.look(60.0).await;
    assert_eq!(c.posts().len(), 1, "The same event is not announced twice");
    c.until(restart_at - TimeDelta::seconds(88)).await;
    let close = c.look(0.0).await;
    assert!(c.posts().len() == 1 && close == TimeDelta::seconds(95), "{close}");

    // Postponed by an hour: told again when the new time comes within the lead time.
    let postponed = restart_at + TimeDelta::hours(1);
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, postponed)]);
    c.look(60.0).await;
    assert_eq!(c.posts().len(), 1);
    c.until(postponed - TimeDelta::minutes(31)).await;
    assert_eq!(c.posts().len(), 1);
    c.until(postponed - TimeDelta::minutes(29)).await;
    let posts = c.posts();
    assert!(posts.len() == 2 && posts[1].title == "⏰ Der Server startet in 30 Minuten neu");
    assert!(posts[1].description.contains(&format!("<t:{}:t>", unix(postponed))));

    // Going down: a restart is told at once, and "online again" says how long it was away.
    c.until(postponed - TimeDelta::seconds(30)).await;
    c.set(vec![restarting(0, "Exiled Lands")]);
    let busy = c.look(0.0).await;
    let down = c.posts();
    assert!(
        down.len() == 3
            && down[2].title == "🔄 Der Server startet jetzt neu"
            && down[2].color == RED
            && busy == BUSY_INTERVAL
    );
    assert_eq!(down[2].description, "Bis gleich – sobald er wieder da ist, steht es hier.");
    c.set(vec![server(0, "Exiled Lands", BotServerState::Stopped)]);
    c.look(20.0).await;
    c.set(vec![restarting(0, "Exiled Lands")]);
    c.look(5.0).await;
    c.set(vec![server(0, "Exiled Lands", BotServerState::Starting)]);
    c.look(25.0).await;
    assert_eq!(c.posts().len(), 3, "A flicker while it is down is not told again");
    c.set(vec![server(0, "Exiled Lands", BotServerState::Online)]);
    c.look(30.0).await;
    let up = c.posts();
    assert!(up.len() == 4 && up[3].title == "🟢 Der Server ist wieder online" && up[3].color == GREEN);
    assert_eq!(
        up[3].description,
        "Der Neustart ist durch – ihr könnt euch wieder einloggen.\n**Offline:** 1 Min. 20 Sek."
    );
    c.look(60.0).await;
    assert_eq!(c.posts().len(), 4);

    // A stop, with a countdown first.
    let stop_at = c.clock.now() + TimeDelta::minutes(10);
    c.set(vec![planned("Exiled Lands", BotPendingAction::Stop, stop_at)]);
    c.look(0.0).await;
    let posts = c.posts();
    assert!(posts.len() == 5 && posts[4].title == "⏰ Der Server wird in 10 Minuten gestoppt");
    assert!(posts[4].description.ends_with(&format!("Stopp um <t:{0}:t> Uhr (<t:{0}:R>).", unix(stop_at))));
    c.until(stop_at).await;
    c.set(vec![server(0, "Exiled Lands", BotServerState::Stopping)]);
    c.look(0.0).await;
    assert!(c.posts()[5].title == "⏹️ Der Server wird jetzt gestoppt" && c.posts()[5].color == RED);
    c.set(vec![server(0, "Exiled Lands", BotServerState::Stopped)]);
    c.look(45.0).await;
    c.set(vec![server(0, "Exiled Lands", BotServerState::Online)]);
    c.look(0.0).await;
    assert_eq!(c.posts()[6].description, "Ihr könnt euch wieder einloggen.\n**Offline:** 45 Sek.");

    // An update restart, and a restart that was only planned (the process was already gone when it was seen).
    c.set(vec![planned("Exiled Lands", BotPendingAction::Update, c.clock.now() + TimeDelta::minutes(5))]);
    c.look(10.0).await;
    assert_eq!(c.posts()[7].title, "⏰ Der Server startet in 5 Minuten für ein Update neu");
    c.set(vec![server(0, "Exiled Lands", BotServerState::Stopped)]);
    c.look(300.0).await;
    assert_eq!(c.posts()[8].title, "🔄 Der Server startet jetzt neu");
    c.set(vec![server(0, "Exiled Lands", BotServerState::Online)]);
    c.look(60.0).await;
    assert_eq!(c.posts().len(), 10);

    // A crash says nothing.
    let before = c.posts().len();
    for (state, seconds) in
        [(BotServerState::Crashed, 10.0), (BotServerState::Starting, 30.0), (BotServerState::Online, 60.0)]
    {
        c.set(vec![server(0, "Exiled Lands", state)]);
        c.look(seconds).await;
    }
    assert_eq!(c.posts().len(), before);

    // A server that is started says it is online, without an offline time and without "again".
    let before = c.posts().len();
    let two = |second: BotServerStatus| vec![server(0, "Exiled Lands", BotServerState::Online), second];
    c.set(two(server(1, "Siptah", BotServerState::Stopped)));
    c.look(10.0).await;
    c.set(two(server(1, "Siptah", BotServerState::Starting)));
    c.look(20.0).await;
    assert_eq!(c.posts().len(), before);
    c.set(two(server(1, "Siptah", BotServerState::Online)));
    c.look(30.0).await;
    let last = c.posts().last().cloned().unwrap();
    assert!(c.posts().len() == before + 1 && last.title == "🟢 Der Server ist online" && last.color == GREEN);
    assert_eq!(last.description, "**Siptah**\nDer Server wurde gestartet – ihr könnt euch jetzt einloggen.");
    c.look(60.0).await;
    assert_eq!(c.posts().len(), before + 1);
    c.set(two(server(1, "Siptah", BotServerState::Stopped)));
    c.look(10.0).await;
    c.set(two(server(1, "Siptah", BotServerState::Online)));
    c.look(40.0).await;
    let last = c.posts().last().cloned().unwrap();
    assert!(
        c.posts().len() == before + 3
            && last.title == "🟢 Der Server ist wieder online"
            && last.description.contains("**Offline:** 40 Sek.")
    );
    c.set(two(restarting(1, "Siptah")));
    c.look(10.0).await;
    assert_eq!(
        c.posts().last().unwrap().description,
        "**Siptah**\nBis gleich – sobald er wieder da ist, steht es hier."
    );

    // Off, or without a webhook: nothing, and nothing old when it is switched on.
    let off_before = c.posts().len();
    *c.policy.lock().unwrap() = Some(Arc::new(policy(&config(|c| c.community_enabled = false))));
    c.set(two(server(1, "Siptah", BotServerState::Online)));
    c.look(10.0).await;
    c.set(vec![restarting(0, "Exiled Lands"), server(1, "Siptah", BotServerState::Online)]);
    c.look(10.0).await;
    *c.policy.lock().unwrap() = Some(Arc::new(policy(&config(|c| c.community_enabled = true))));
    *c.url.lock().unwrap() = None;
    c.look(10.0).await;
    assert_eq!(c.posts().len(), off_before);
    *c.url.lock().unwrap() = Some(URL.into());
    c.look(10.0).await;
    assert_eq!(c.posts().len(), off_before, "Switched on again it starts with a fresh look");

    // A refusing webhook: no failure, the next message goes out when it works again.
    *c.hooks.refuse.lock().unwrap() = true;
    c.set(vec![restarting(0, "Exiled Lands"), restarting(1, "Siptah")]);
    c.look(10.0).await;
    *c.hooks.refuse.lock().unwrap() = false;

    // English.
    *c.policy.lock().unwrap() = Some(Arc::new(policy(&config(|c| {
        c.community_enabled = true;
        c.language = "en".into();
    }))));
    let at = c.clock.now() + TimeDelta::minutes(30);
    c.set(vec![planned("Exiled Lands", BotPendingAction::Restart, at), server(1, "Siptah", BotServerState::Online)]);
    let english_before = c.posts().len();
    c.look(0.0).await;
    c.look(5.0).await;
    let english = c.posts().into_iter().skip(english_before).find(|p| p.title.starts_with('⏰')).expect("announced");
    assert_eq!(english.title, "⏰ The server restarts in 30 minutes");
    assert!(
        english
            .description
            .starts_with("**Exiled Lands**\nPlease find a safe place and log out in time.\nRestart at <t:")
    );
    let en = &BotCommunityTexts::ENGLISH;
    assert!(
        en.duration(TimeDelta::seconds(80)) == "1 min 20 s" && en.duration(TimeDelta::seconds(3900)) == "1 h 5 min"
    );
    c.log.dispose();
}

/// A launcher whose status is turned into what the bot sees by [`to_bot_status`] (the `Scene` of the C# checks).
struct Scene {
    c: Community,
    started: UtcTime,
    last: Mutex<Option<LauncherServerStatus>>,
}

impl Scene {
    fn new() -> Self {
        let c = Community::new(config(|c| c.community_enabled = true));
        let started = c.clock.now() - TimeDelta::hours(5);
        Self { c, started, last: Mutex::new(None) }
    }

    fn launcher(
        &self,
        state: Option<LauncherProcessState>,
        change: impl FnOnce(&mut LauncherServerStatus),
    ) -> LauncherServerStatus {
        let mut status = LauncherServerStatus {
            instance: 0,
            save_name: "Exiles".into(),
            server_name: "Schatten und Licht".into(),
            installed: true,
            state,
            started: Some(self.started),
            ..Default::default()
        };
        change(&mut status);
        status
    }

    fn online(&self) -> LauncherServerStatus {
        self.launcher(Some(LauncherProcessState::Online), |_| {})
    }

    // The new status is seen at the end of the time that passes; on the way the log looks at the one before.
    async fn look(&self, status: LauncherServerStatus, advance_seconds: i64) {
        let target = self.c.clock.now() + TimeDelta::seconds(advance_seconds);
        let earlier = self.last.lock().unwrap().clone().unwrap_or_else(|| status.clone());
        while target - self.c.clock.now() > CALM_INTERVAL {
            self.c.set(vec![to_bot_status(&earlier, self.c.clock.now())]);
            let due = self.c.log.refresh(&CancellationToken::new()).await;
            self.c.clock.advance(due);
        }
        *self.c.clock.0.lock().unwrap() = target;
        *self.last.lock().unwrap() = Some(status.clone());
        self.c.set(vec![to_bot_status(&status, target)]);
        self.c.log.refresh(&CancellationToken::new()).await;
        self.c.log.flush(Duration::from_secs(5)).await;
    }

    fn counting(&self, end: UtcTime) -> LauncherServerStatus {
        self.launcher(Some(LauncherProcessState::Online), |x| {
            x.countdown_running = true;
            x.countdown_restarts = true;
            x.countdown_ends = Some(end);
            x.sequence_running = true;
        })
    }
}

#[tokio::test]
async fn an_automatic_restart_from_the_launcher() {
    let scene = Scene::new();
    let restart_at = scene.c.clock.now() + TimeDelta::minutes(45);
    scene.look(scene.online(), 0).await;
    let scheduled = scene.launcher(Some(LauncherProcessState::Online), |x| x.next_scheduled_restart = Some(restart_at));
    scene.look(scheduled.clone(), 60).await;
    assert!(scene.c.posts().is_empty());
    scene.look(scheduled, 14 * 60).await;
    assert_eq!(scene.c.titles(), ["⏰ Der Server startet in 30 Minuten neu"]);
    let countdown = scene.launcher(Some(LauncherProcessState::Online), |x| {
        x.countdown_running = true;
        x.countdown_restarts = true;
        x.countdown_ends = Some(restart_at + TimeDelta::seconds(3));
        x.restart_requested = true;
        x.sequence_running = true;
    });
    scene.look(countdown, 25 * 60).await;
    assert_eq!(scene.c.posts().len(), 1, "The countdown of that very restart is not announced a second time");
    scene
        .look(
            scene.launcher(Some(LauncherProcessState::Stopping), |x| {
                x.process_restarts = true;
                x.sequence_running = true;
            }),
            5 * 60,
        )
        .await;
    scene.look(scene.launcher(None, |x| x.shutting_down = true), 20).await;
    scene.look(scene.launcher(None, |x| x.starting = true), 30).await;
    scene.look(scene.launcher(Some(LauncherProcessState::Running), |_| {}), 20).await;
    scene.look(scene.online(), 20).await;
    assert_eq!(
        scene.c.titles(),
        [
            "⏰ Der Server startet in 30 Minuten neu",
            "🔄 Der Server startet jetzt neu",
            "🟢 Der Server ist wieder online"
        ]
    );
    let back = scene.c.posts()[2].description.clone();
    assert!(back.starts_with("Der Neustart ist durch") && back.ends_with("**Offline:** 1 Min. 30 Sek."), "{back}");
}

#[tokio::test]
async fn postponed_and_released_again() {
    let scene = Scene::new();
    let end = scene.c.clock.now() + TimeDelta::minutes(30);
    let counting = scene.counting(end);
    scene.look(counting.clone(), 0).await;
    assert_eq!(scene.c.titles(), ["⏰ Der Server startet in 30 Minuten neu"]);
    let postponed = scene.launcher(Some(LauncherProcessState::Online), |x| {
        x.restart_postponed = true;
        x.paused_until = Some(end + TimeDelta::minutes(25));
        x.restart_warning_lead = TimeDelta::minutes(5);
    });
    scene.look(postponed.clone(), 120).await;
    let told = scene.c.posts();
    assert!(told.len() == 2 && told[1].title == "⏸️ Der Neustart wurde verschoben" && told[1].color == BLUE);
    assert!(
        told[1].description.contains(&format!("<t:{}:t>", unix(end + TimeDelta::minutes(30))))
            && told[1].description.contains("Kurz vorher")
    );
    scene.look(postponed, 60).await;
    assert_eq!(scene.c.posts().len(), 2);
    scene.look(counting, 60).await;
    let back = scene.c.posts();
    assert!(
        back.len() == 3
            && back[2].title == "⏰ Der Server startet in 26 Minuten neu"
            && back[2].description.contains(&format!("<t:{}:t>", unix(end)))
    );
}

#[tokio::test]
async fn cancelled_reported_or_after_eight_seconds() {
    let scene = Scene::new();
    let end = scene.c.clock.now() + TimeDelta::minutes(20);
    scene.look(scene.counting(end), 0).await;
    let marker = scene.c.clock.now() + TimeDelta::seconds(25);
    scene.look(scene.launcher(Some(LauncherProcessState::Online), |x| x.countdown_cancelled = Some(marker)), 30).await;
    let reported = scene.c.posts();
    assert!(
        reported.len() == 2
            && reported[1].title == "✅ Der Neustart fällt aus"
            && reported[1].timestamp == Some(scene.c.clock.now())
    );

    let older = Scene::new();
    let old_marker = older.c.clock.now() - TimeDelta::hours(3);
    let older_end = older.c.clock.now() + TimeDelta::minutes(20);
    older
        .look(
            older.launcher(Some(LauncherProcessState::Online), |x| {
                x.countdown_running = true;
                x.countdown_restarts = true;
                x.countdown_ends = Some(older_end);
                x.sequence_running = true;
                x.countdown_cancelled = Some(old_marker);
            }),
            0,
        )
        .await;
    older
        .look(older.launcher(Some(LauncherProcessState::Online), |x| x.countdown_cancelled = Some(old_marker)), 3)
        .await;
    assert_eq!(older.c.posts().len(), 1, "An old cancel marker says nothing about a later announcement");

    let scene = Scene::new();
    let end = scene.c.clock.now() + TimeDelta::minutes(20);
    let counting = scene.counting(end);
    scene.look(counting.clone(), 0).await;
    scene.look(scene.online(), 30).await;
    assert_eq!(scene.c.posts().len(), 1, "A countdown that is gone is not called cancelled at the first look");
    scene.look(counting.clone(), 3).await;
    scene.look(scene.online(), 3).await;
    assert_eq!(scene.c.posts().len(), 1);
    let wait = scene.c.log.refresh(&CancellationToken::new()).await;
    assert!(wait <= BUSY_INTERVAL);
    scene.look(scene.online(), 5).await;
    assert_eq!(scene.c.posts().len(), 1, "5 seconds are not yet sure");
    scene.look(scene.online(), 5).await;
    let cancelled = scene.c.posts();
    assert!(cancelled.len() == 2 && cancelled[1].title == "✅ Der Neustart fällt aus" && cancelled[1].color == GREEN);
    assert_eq!(cancelled[1].description, "Der angekündigte Neustart findet nicht statt – der Server bleibt online.");
    scene.look(scene.online(), 60).await;
    scene.look(scene.online(), 60).await;
    assert_eq!(scene.c.posts().len(), 2);
    scene.look(counting, 30).await;
    assert!(scene.c.posts().len() == 3 && scene.c.posts()[2].title.starts_with('⏰'), "a new plan is announced again");

    // A restart that happens as announced is never called cancelled; a sequence of the save is no cancellation.
    let scene = Scene::new();
    let at = scene.c.clock.now() + TimeDelta::minutes(20);
    let restart = scene.counting(at);
    scene.look(restart.clone(), 0).await;
    scene.look(restart, 19 * 60 + 30).await;
    scene.look(scene.online(), 20).await;
    scene.look(scene.launcher(None, |x| x.shutting_down = true), 20).await;
    assert!(!scene.c.titles().iter().any(|t| t.contains("fällt aus")), "{:?}", scene.c.titles());
    let scene = Scene::new();
    scene.look(scene.counting(scene.c.clock.now() + TimeDelta::minutes(20)), 0).await;
    let in_sequence = scene.launcher(Some(LauncherProcessState::Online), |x| x.sequence_running = true);
    for _ in 0..4 {
        scene.look(in_sequence.clone(), 30).await;
    }
    assert_eq!(scene.c.titles(), ["⏰ Der Server startet in 20 Minuten neu"]);
    scene
        .look(
            scene.launcher(Some(LauncherProcessState::Stopping), |x| {
                x.process_restarts = true;
                x.sequence_running = true;
            }),
            20,
        )
        .await;
    assert_eq!(scene.c.titles(), ["⏰ Der Server startet in 20 Minuten neu", "🔄 Der Server startet jetzt neu"]);
}

#[tokio::test]
async fn old_news_after_a_long_silence() {
    let scene = Scene::new();
    scene.look(scene.online(), 0).await;
    let stopped = scene.launcher(Some(LauncherProcessState::Stopped), |_| {});
    // The bot was away for 20 minutes: what happened meanwhile is not told as happening now.
    *scene.c.clock.0.lock().unwrap() += TimeDelta::minutes(20);
    scene.c.set(vec![to_bot_status(&stopped, scene.c.clock.now())]);
    scene.c.log.refresh(&CancellationToken::new()).await;
    scene.c.log.flush(Duration::from_secs(5)).await;
    assert!(scene.c.posts().is_empty(), "{:?}", scene.c.titles());
}
