//! Tests of the launcher flows with fake processes, Steam, query, RCon and webhooks, a paused clock and real files
//! in a temporary folder (ports of `CrashLauncherChecks`, `ServerStabilityChecks`, `ServerStopChecks`,
//! `ServerUpdateChecks` and the launcher parts of `ModUpdateChecks`, plus the flows of the inventory).

use super::*;
use crate::settings::SettingsStore;
use crate::testing::{FakeIp, FakeNotifier, FakeOs, FakeRest, FakeSteam, FakeWatchers, base_time, fake_deps};
use std::future::Future;
use std::path::Path;
use std::time::Duration;
use std::time::SystemTime;
use tokio::task::LocalSet;
use trebuchet_core::constants::{FILE_CLIENT_BE_BIN, FILE_SERVER_BIN, FILE_START_DATE_JSON};
use trebuchet_data::config::auto_update_status;
use trebuchet_data::sequence::{
    BroadcastAction, DiscordWebhookAction, MainAction as SavedMainAction, RestRequestAction, SequenceAction,
    WaitAction, WaitOfflineAction, WaitOnlineAction,
};
use trebuchet_data::{ModListProfile, RestartWarning, TimeSpan};
use trebuchet_steam::SteamStatus;

pub(crate) const WEBHOOK: &str = "https://discord.com/api/webhooks/1/abc";

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub launcher: Rc<Launcher>,
    pub settings: SettingsStore,
    pub os: Arc<FakeOs>,
    pub steam: Arc<FakeSteam>,
    pub watchers: Arc<FakeWatchers>,
    pub notifier: Arc<FakeNotifier>,
    pub rest: Arc<FakeRest>,
    pub ip: Arc<FakeIp>,
    pub events: broadcast::Receiver<LauncherEvent>,
}

/// Runs a test on a `LocalSet`, like the launcher thread.
pub(crate) async fn local<F: Future>(test: F) -> F::Output {
    LocalSet::new().run_until(test).await
}

/// Lets the spawned tasks run (paused time moves on only when nothing else can run).
pub(crate) async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(1)).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

impl Harness {
    /// A launcher with `count` instances (all installed), automatic updates `auto_update`.
    pub fn new(count: i32, auto_update: i32) -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let root = dir.path().to_path_buf();
        let (deps, settings, fakes) = fake_deps(&root, count, auto_update);
        let (events, receiver) = broadcast::channel(4096);
        let (snapshot, _) = watch::channel(Arc::new(LauncherSnapshot::default()));
        let (launcher, state_events) = Launcher::new(deps, events, snapshot);
        tokio::task::spawn_local(launcher.clone().run_state_events(state_events));
        Self {
            _dir: dir,
            root,
            launcher,
            settings,
            os: fakes.os,
            steam: fakes.steam,
            watchers: fakes.watchers,
            notifier: fakes.notifier,
            rest: fakes.rest,
            ip: fakes.ip,
            events: receiver,
        }
    }

    /// Writes a server save and selects it with an empty mod list for `instance`.
    pub fn save(&self, instance: i32, name: &str, change: impl FnOnce(&mut ServerProfile)) {
        let mut profile = ServerProfile {
            source_query_port: 27015 + instance,
            rcon_port: 25575 + instance,
            enable_rcon: true,
            discord_web_hook_notifications: WEBHOOK.to_string(),
            ..ServerProfile::default()
        };
        change(&mut profile);
        let files = self.launcher.files();
        files.files.server.save(name, &profile).expect("save written");
        self.select(instance, name, "Mods");
    }

    /// Selects a save and a mod list (created empty when missing) for an instance.
    pub fn select(&self, instance: i32, save: &str, mods: &str) {
        let files = self.launcher.files();
        if !files.files.mods.exists(mods) {
            files.files.mods.save(mods, &ModListProfile::default()).expect("mod list written");
        }
        let save_uri = files.files.server.reference(save).uri();
        let mods_uri = files.files.mods.reference(mods).uri();
        self.settings
            .update(|c| c.set_instance_parameters(usize::try_from(instance).unwrap_or(0), &mods_uri, &save_uri));
    }

    /// A mod list with installed workshop mods.
    pub fn mod_list(&self, name: &str, ids: &[u64]) {
        let files = self.launcher.files();
        for id in ids {
            let folder = files.paths.workshop_folder().join("440900").join(id.to_string());
            std::fs::create_dir_all(&folder).expect("mod folder");
            std::fs::write(folder.join("mod.pak"), "pak").expect("mod file");
        }
        let list = ModListProfile { modlist: ids.iter().map(u64::to_string).collect() };
        files.files.mods.save(name, &list).expect("mod list written");
    }

    pub fn server(&self, instance: i32) -> Rc<ServerProcess> {
        self.launcher.process(instance).expect("server runs")
    }

    pub fn state(&self, instance: i32) -> Option<ProcessState> {
        self.launcher.process(instance).map(|p| p.state())
    }

    /// Starts a server and lets its watcher be added.
    pub async fn start(&self, instance: i32) {
        self.launcher.catapult_server(instance).await.expect("server starts");
        assert!(self.launcher.process(instance).is_some(), "instance {instance} runs");
    }

    /// Refreshes every server like the tick does.
    pub async fn refresh(&self) {
        let servers: Vec<_> = self.launcher.state.borrow().servers.values().cloned().collect();
        for server in servers {
            server.refresh().await;
        }
        settle().await;
    }

    /// The query of an instance (its port is 27015 + instance) answers.
    pub fn online(&self, instance: i32, players: i32) {
        self.watchers.query(27015 + instance).set(true, players, 40);
    }

    /// The shipping process of an instance exits (it crashed, or stopped after a stop request).
    pub fn exit(&self, instance: i32) {
        let pid = self.server(instance).pid();
        self.os.exit(pid);
    }

    pub fn rcon(&self, instance: i32) -> Vec<String> {
        self.watchers.rcon_sent(instance)
    }

    pub fn discord(&self) -> Vec<String> {
        self.notifier.messages()
    }

    /// Ticks until the condition holds, at most `rounds` ticks 2 s apart.
    pub async fn tick_until(&self, rounds: usize, condition: impl Fn(&Self) -> bool) -> bool {
        for _ in 0..rounds {
            if condition(self) {
                return true;
            }
            self.launcher.tick().await;
            settle().await;
            tokio::time::advance(Duration::from_secs(2)).await;
            settle().await;
        }
        condition(self)
    }
}

fn running_shipping(h: &Harness) -> Vec<u32> {
    h.os.running(FILE_SERVER_BIN)
}

#[tokio::test(start_paused = true)]
async fn a_start_links_the_save_writes_the_ini_and_watches_the_server() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.mod_list("Mods", &[111, 222]);
        h.save(0, "Main", |p| p.server_name = "Exiles".into());
        h.select(0, "Main", "Mods");
        h.start(0).await;
        let files = h.launcher.files();
        let saved = h.launcher.instance_path(0).join("ConanSandbox").join("Saved");
        assert_eq!(trebuchet_os::links::link_target(&saved).unwrap(), Some(files.files.server.directory("Main")));
        let engine = files.files.server.directory("Main").join("Config").join("WindowsServer").join("Engine.ini");
        assert!(std::fs::read_to_string(engine).unwrap().contains("ServerName = Exiles"));
        let spawned = h.os.spawned();
        assert_eq!(spawned.len(), 1);
        assert!(spawned[0].program.ends_with("ConanSandboxServer.exe"));
        assert!(
            spawned[0]
                .arguments
                .starts_with("/Game/Maps/ConanSandbox/ConanSandbox -useallavailablecores -MaxPlayers=30 -modlist=\"")
        );
        let mod_file = spawned[0].arguments.split("-modlist=\"").nth(1).unwrap().trim_end_matches('"').to_string();
        let lines = std::fs::read_to_string(&mod_file).unwrap();
        assert_eq!(lines.lines().count(), 2, "one resolved path per mod: {lines}");
        assert!(Path::new(&mod_file).file_name().unwrap().to_string_lossy().starts_with("trebuchet-mods-server0-"));
        assert!(h.launcher.files().paths.server_instance_path().join(FILE_START_DATE_JSON).is_file());
        assert_eq!(h.state(0), Some(ProcessState::Running));
        assert!(h.watchers.logs()[0].2, "a new server's log is read from its beginning");
        assert!(h.os.applied_settings().len() == 1, "priority and affinity applied");

        // A second start of the running instance does nothing.
        h.launcher.catapult_server(0).await.unwrap();
        assert_eq!(h.os.spawned().len(), 1);

        // CrashLauncherChecks: a save used by a running server is not started twice.
        h.select(1, "Main", "Mods");
        let locked = h.launcher.catapult_server(1).await;
        assert!(matches!(locked, Err(LauncherError::ProfileLocked(_))), "{locked:?}");

        // The server goes online: Discord is told.
        h.online(0, 0);
        h.refresh().await;
        assert_eq!(h.state(0), Some(ProcessState::Online));
        assert_eq!(h.discord(), ["Server Exiles is now online"]);
    })
    .await;
}

/// The server answers for the first time: its start is measured from Trebuchet's preparation and its log, and the
/// report is in the status of the instance.
#[tokio::test(start_paused = true)]
async fn the_start_of_a_server_is_measured_when_it_goes_online() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.mod_list("Mods", &[111]);
        h.save(0, "Main", |_| {});
        h.select(0, "Main", "Mods");
        h.start(0).await;
        let logs = h.launcher.files().files.server.directory("Main").join("Logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("ConanSandbox.log"),
            "[2026.12.17-10.00.00:000][  0]LogInit: Display: Starting Game.\n\
             [2026.12.17-10.00.30:000][  0]LogModManager: AddCurrentlyLoadedModControllers\n\
             [2026.12.17-10.01.20:000][  0]LogLoad: Took 50.000 seconds to LoadMap(/Game/Maps/ConanSandbox/ConanSandbox)\n",
        )
        .unwrap();
        assert!(h.launcher.build_snapshot().servers[0].status.last_start.is_none());
        h.online(0, 0);
        h.refresh().await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let report = h.launcher.build_snapshot().servers[0].status.last_start.clone().expect("measured");
        assert!(report.prepare.is_some(), "Trebuchet's own part is measured");
        let log = report.log.as_ref().expect("the log of this start is read");
        assert_eq!(log.engine, Some(Duration::from_secs(30)));
        assert_eq!(log.map, Some(Duration::from_secs(50)));
        assert_eq!(log.pauses[0].took, Duration::from_secs(50));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn crash_launcher_checks_a_running_server_without_junction_does_not_block_other_starts() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        // Instance 0 runs outside Trebuchet, its ini has a query port out of range.
        let files = h.launcher.files();
        let ini = h.launcher.instance_path(0).join("ConanSandbox").join("Saved").join("Config").join("WindowsServer");
        std::fs::create_dir_all(&ini).unwrap();
        std::fs::write(ini.join("Engine.ini"), "[OnlineSubsystemSteam]\nGameServerQueryPort=270150\n").unwrap();
        h.os.add_process(FILE_SERVER_BIN, Some(files.paths.instance_internal_binary(0)));
        h.launcher.find_existing_servers().await;
        assert!(h.launcher.process(0).is_some(), "a running server with a query port out of range is attached");
        assert!(!h.watchers.logs()[0].2, "an attached server's log is read from its last part");

        h.save(1, "B", |_| {});
        h.launcher.catapult_server(1).await.expect("another instance starts");
        assert!(h.launcher.process(1).is_some());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn crash_launcher_checks_a_crash_ends_the_countdown() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_early_when_empty = false);
        h.start(0).await;
        let launcher = h.launcher.clone();
        let countdown = tokio::task::spawn_local(async move {
            launcher.restart_server_in(0, TimeDelta::minutes(30), Some("check".into()), true).await;
        });
        settle().await;
        assert!(h.launcher.is_countdown_running(0), "the restart in 30 minutes counts down");
        assert_eq!(h.rcon(0), ["broadcast Conan Exiles Dedicated Server restarts in 30 min. Reason: check"]);
        h.exit(0);
        h.refresh().await;
        tokio::time::advance(Duration::from_secs(2)).await;
        settle().await;
        assert!(countdown.is_finished(), "a crash ends the countdown");
        assert!(!h.launcher.is_countdown_running(0));
        assert_eq!(h.state(0), Some(ProcessState::Crashed));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn stop_with_backup_and_notice() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.backup_on_shutdown = true);
        h.start(0).await;
        let folder = h.launcher.files().files.server.directory("A");
        std::fs::write(folder.join("game.db"), "db").unwrap();
        h.launcher.close_server(0, None).await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert_eq!(h.discord(), ["Server Shutdown: Manual shutdown requested"]);
        settle().await;
        assert_eq!(h.rcon(0), ["shutdown"], "without Ctrl+C the RCon shutdown is sent");
        h.exit(0);
        h.refresh().await;
        assert_eq!(h.state(0), Some(ProcessState::Stopped));
        h.launcher.clean_stopped_processes();
        assert!(h.launcher.process(0).is_none());
        assert!(h.launcher.server_statuses()[0].shutting_down || h.launcher.state.borrow().shutdown_tasks.is_empty());
        for _ in 0..50 {
            settle().await;
            if h.launcher.state.borrow().shutdown_tasks.is_empty() {
                break;
            }
        }
        let backups = h.launcher.files().paths.backup_directory().join("Server.A");
        let day = std::fs::read_dir(&backups).unwrap().next().unwrap().unwrap().path();
        let time = std::fs::read_dir(&day).unwrap().next().unwrap().unwrap().path();
        assert!(time.join("game.db").is_file(), "the shutdown backup took the database");
        assert!(!h.launcher.server_statuses()[0].shutting_down);
        assert_eq!(running_shipping(&h).len(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn crashed_servers_restart_three_times_in_fifteen_minutes() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_when_down = true);
        h.start(0).await;
        for round in 0..3 {
            h.exit(0);
            assert!(
                h.tick_until(10, |h| h.state(0) == Some(ProcessState::Running) && h.os.spawned().len() == round + 2)
                    .await,
                "crash {round} is restarted"
            );
        }
        h.exit(0);
        assert!(!h.tick_until(10, |h| h.os.spawned().len() == 5).await, "the fourth crash is not restarted");
        assert!(h.discord().iter().any(|m| m.contains("crashed 3 times within 15 minutes")), "{:?}", h.discord());
        assert!(h.discord().iter().filter(|m| m.contains("has crashed")).count() >= 4);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn restart_warnings_count_down_and_start_again() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.use_restart_warnings = true;
            p.restart_warnings = vec![
                RestartWarning::new(TimeSpan::from_minutes(2), "2 min {reason}"),
                RestartWarning::new(TimeSpan::from_minutes(1), "1 min"),
            ];
        });
        h.start(0).await;
        h.online(0, 3);
        h.refresh().await;
        let launcher = h.launcher.clone();
        let restart = tokio::task::spawn_local(async move { launcher.restart_server_manual(0, None).await });
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.countdown_running && status.countdown_restarts && !status.countdown_automatic);
        let ends = status.countdown_ends_utc.unwrap();
        assert!(
            ends >= base_time() + TimeDelta::minutes(2)
                && ends < base_time() + TimeDelta::minutes(2) + TimeDelta::seconds(1)
        );
        assert_eq!(h.rcon(0), ["broadcast 2 min Manual restart requested"]);
        tokio::time::sleep(Duration::from_secs(61)).await;
        assert_eq!(h.rcon(0).len(), 2);
        // The server empties: the restart follows at once.
        h.online(0, 0);
        h.refresh().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        settle().await;
        assert!(restart.is_finished());
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert!(h.server(0).request_restart());
        assert!(
            h.discord().contains(&"Restarting the server... Reason: Manual restart requested".to_string()),
            "{:?}",
            h.discord()
        );
        h.exit(0);
        assert!(h.tick_until(10, |h| h.os.spawned().len() == 2 && h.state(0) == Some(ProcessState::Running)).await);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn starting_sequence_runs_its_main_action_and_waits_online() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.starting_sequence.actions = vec![
                SequenceAction::MainAction(SavedMainAction {}),
                SequenceAction::WaitOnline(WaitOnlineAction { cancel_on_failure: true, ..Default::default() }),
                SequenceAction::Broadcast(BroadcastAction { message: "Up {servername}".into(), ..Default::default() }),
            ];
        });
        let launcher = h.launcher.clone();
        let start = tokio::task::spawn_local(async move { launcher.catapult_server(0).await });
        settle().await;
        assert!(h.launcher.process(0).is_some(), "the main action started it");
        assert!(h.launcher.server_statuses()[0].sequence_running);
        h.online(0, 0);
        h.refresh().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        settle().await;
        assert!(start.is_finished());
        assert_eq!(h.rcon(0), ["broadcast Up Conan Exiles Dedicated Server"]);
        assert!(!h.launcher.server_statuses()[0].sequence_running);
    })
    .await;
}

/// 13:00 local at the start of the clock; a schedule at `minutes` after midnight (local), 10 min minimum uptime.
fn schedule(minutes: i64, warnings: bool) -> impl FnOnce(&mut ServerProfile) {
    move |p: &mut ServerProfile| {
        p.auto_restart = true;
        p.auto_restart_daily_time = vec![TimeSpan::from_minutes(minutes)];
        p.auto_restart_min_uptime = TimeSpan::from_minutes(10);
        p.use_restart_warnings = warnings;
        p.restart_early_when_empty = false;
    }
}

async fn advance(minutes: u64) {
    tokio::time::advance(Duration::from_secs(minutes * 60)).await;
    settle().await;
}

#[tokio::test(start_paused = true)]
async fn scheduled_restart_without_warnings_goes_down_at_its_time() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", schedule(13 * 60 + 10, false));
        h.start(0).await;
        let status = &h.launcher.server_statuses()[0];
        assert_eq!(status.next_scheduled_restart_utc, Some(base_time() + TimeDelta::minutes(10)));
        assert_eq!(status.restart_warning_lead, TimeDelta::zero());
        advance(9).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "before the time nothing happens");
        advance(1).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert!(h.server(0).request_restart());
        assert_eq!(h.discord(), ["Server Shutdown: Automated Restart"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn scheduled_restart_respects_the_starts_per_day() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            schedule(13 * 60 + 10, false)(p);
            p.auto_restart_max_per_day = 1;
        });
        h.start(0).await;
        assert_eq!(h.launcher.start_count_today(0), 1);
        let status = &h.launcher.server_statuses()[0];
        assert_eq!(
            status.next_scheduled_restart_utc,
            Some(base_time() + TimeDelta::days(1) + TimeDelta::minutes(10)),
            "today is full: tomorrow"
        );
        advance(10).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "one start today already");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pause_postpones_the_scheduled_countdown_until_it_is_over() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", schedule(13 * 60 + 15, true));
        h.start(0).await;
        h.online(0, 2);
        h.refresh().await;
        let status = &h.launcher.server_statuses()[0];
        assert_eq!(status.restart_warning_lead, TimeDelta::minutes(5));
        assert_eq!(status.next_scheduled_restart_utc, Some(base_time() + TimeDelta::minutes(15)));
        advance(10).await;
        h.launcher.tick().await;
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.countdown_running && status.countdown_restarts && status.countdown_automatic, "{status:?}");
        assert!(status.restart_requested);
        assert_eq!(h.rcon(0), ["broadcast The server will restart in 5 minutes... Reason: Automated Restart"]);

        h.launcher.pause_automatic_restarts(0, TimeDelta::minutes(30), true).await;
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(!status.countdown_running && status.restart_postponed, "{status:?}");
        assert_eq!(
            status.paused_until_utc,
            Some(h.launcher.now() + TimeDelta::minutes(30) - TimeDelta::milliseconds(0))
                .map(|_| status.paused_until_utc.unwrap())
        );
        assert_eq!(
            h.rcon(0).last().unwrap(),
            "broadcast The restart of Conan Exiles Dedicated Server is postponed by 30 minutes."
        );
        advance(20).await;
        h.launcher.tick().await;
        settle().await;
        assert!(!h.launcher.is_countdown_running(0), "still paused");
        advance(11).await;
        h.launcher.tick().await;
        settle().await;
        assert!(
            h.launcher.is_countdown_running(0),
            "the pause is over: the postponed restart begins with its countdown"
        );
        assert!(!h.launcher.server_statuses()[0].restart_postponed);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn cancelling_an_automatic_countdown_holds_the_schedule() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", schedule(13 * 60 + 15, true));
        h.start(0).await;
        advance(10).await;
        h.launcher.tick().await;
        settle().await;
        assert!(h.launcher.is_countdown_running(0));
        let hold = h.launcher.cancel_countdown(0, true).await;
        assert_eq!(hold, Some(CANCEL_HOLD));
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(
            !status.countdown_running && status.countdown_cancelled_utc.is_some() && status.paused_until_utc.is_some()
        );
        assert!(!status.restart_postponed, "cancelled, not postponed");
        assert_eq!(
            h.rcon(0).last().unwrap(),
            "broadcast The announced restart or shutdown of Conan Exiles Dedicated Server is cancelled."
        );
        h.launcher.tick().await;
        settle().await;
        assert!(!h.launcher.is_countdown_running(0), "the window is held");
        assert_eq!(h.launcher.cancel_countdown(0, true).await, None, "nothing to cancel");

        // A countdown somebody started by hand just ends.
        let launcher = h.launcher.clone();
        tokio::task::spawn_local(
            async move { launcher.restart_server_in(0, TimeDelta::minutes(10), None, true).await },
        );
        settle().await;
        assert!(
            h.launcher.server_statuses()[0].countdown_running && !h.launcher.server_statuses()[0].countdown_automatic
        );
        let paused_before = h.launcher.automatic_restarts_pause(0);
        assert_eq!(h.launcher.cancel_countdown(0, false).await, Some(TimeDelta::zero()));
        assert_eq!(h.launcher.automatic_restarts_pause(0), paused_before, "no new hold");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn postponing_a_restart_moves_its_end_and_resuming_brings_it_back() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.use_restart_warnings = true;
            p.restart_early_when_empty = false;
        });
        h.start(0).await;
        let launcher = h.launcher.clone();
        tokio::task::spawn_local(
            async move { launcher.restart_server_in(0, TimeDelta::minutes(10), None, true).await },
        );
        settle().await;
        let planned = h.launcher.server_statuses()[0].countdown_ends_utc.unwrap();
        assert!(h.launcher.postpone_restart(0, TimeDelta::minutes(20), true).await);
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.restart_postponed && !status.countdown_running);
        // The restart goes down 20 minutes later: the pause ends one warning lead (5 min) before that.
        let paused = status.paused_until_utc.unwrap();
        let expected = planned + TimeDelta::minutes(20) - TimeDelta::minutes(5);
        assert!((paused - expected).num_milliseconds().abs() < 100, "{paused} {expected}");
        assert_eq!(
            h.rcon(0).last().unwrap(),
            "broadcast The restart of Conan Exiles Dedicated Server is postponed by 20 minutes."
        );

        // Extending the pause tells the players again.
        assert!(h.launcher.extend_automatic_restarts_pause(0, TimeDelta::minutes(10), true).await);
        assert_eq!(
            h.rcon(0).last().unwrap(),
            "broadcast The restart of Conan Exiles Dedicated Server is postponed by 10 minutes."
        );
        assert_eq!(h.launcher.automatic_restarts_pause(0), Some(paused + TimeDelta::minutes(10)));

        // Lifting the pause early: the restart goes down at its old time, with the warnings that still fit.
        h.launcher.resume_automatic_restarts(0);
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.countdown_running && !status.restart_postponed && status.paused_until_utc.is_none());
        let ends = status.countdown_ends_utc.unwrap();
        assert!((ends - planned).num_milliseconds().abs() < 100, "{ends} {planned}");
        assert!(!h.launcher.extend_automatic_restarts_pause(0, TimeDelta::minutes(10), true).await, "not paused");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_short_postponement_replaces_the_countdown() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.use_restart_warnings = true;
            p.restart_early_when_empty = false;
        });
        h.start(0).await;
        let launcher = h.launcher.clone();
        tokio::task::spawn_local(async move { launcher.restart_server_in(0, TimeDelta::minutes(2), None, true).await });
        settle().await;
        let planned = h.launcher.server_statuses()[0].countdown_ends_utc.unwrap();
        let launcher = h.launcher.clone();
        tokio::task::spawn_local(async move { launcher.postpone_restart(0, TimeDelta::minutes(1), true).await });
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.countdown_running && !status.restart_postponed && status.paused_until_utc.is_none());
        let ends = status.countdown_ends_utc.unwrap();
        assert!((ends - planned - TimeDelta::minutes(1)).num_milliseconds().abs() < 100);
        assert!(!status.countdown_automatic, "it stays a countdown started by hand");
        assert!(!h.launcher.postpone_stop(0, TimeDelta::minutes(5)).await, "no stop countdown runs");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_timed_stop_warns_and_can_be_postponed() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_early_when_empty = false);
        h.start(0).await;
        let launcher = h.launcher.clone();
        let stop = tokio::task::spawn_local(async move {
            launcher.close_server_in(0, TimeDelta::minutes(4), Some("RP".into())).await
        });
        settle().await;
        let status = &h.launcher.server_statuses()[0];
        assert!(status.countdown_running && !status.countdown_restarts);
        assert_eq!(h.rcon(0), ["broadcast Conan Exiles Dedicated Server shuts down in 4 min. Reason: RP"]);
        let launcher = h.launcher.clone();
        let postponed =
            tokio::task::spawn_local(async move { launcher.postpone_stop(0, TimeDelta::minutes(10)).await });
        settle().await;
        assert!(stop.is_finished(), "the old countdown was replaced");
        let ends = h.launcher.server_statuses()[0].countdown_ends_utc.unwrap();
        assert!((ends - h.launcher.now() - TimeDelta::minutes(10)).num_milliseconds().abs() < 100);
        assert_eq!(
            h.rcon(0).last().unwrap(),
            "broadcast Conan Exiles Dedicated Server shuts down in 10 min. Reason: RP"
        );
        tokio::time::sleep(Duration::from_secs(601)).await;
        settle().await;
        assert!(postponed.is_finished());
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert!(!h.server(0).request_restart());
        assert!(h.discord().contains(&"Server Shutdown: RP".to_string()), "{:?}", h.discord());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_first_start_waits_while_the_window_asks_for_an_update() {
    local(async {
        use std::sync::atomic::Ordering;
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_when_down = true);
        let hold = h.launcher.deps.options.hold_catapult.clone();
        hold.store(true, Ordering::SeqCst);
        h.launcher.tick().await;
        h.launcher.tick().await;
        settle().await;
        assert!(!h.launcher.server_statuses()[0].starting, "nothing starts while the update question is open");
        assert!(h.os.spawned().is_empty());
        hold.store(false, Ordering::SeqCst);
        assert!(
            h.tick_until(5, |h| !h.os.spawned().is_empty()).await,
            "\"Later\": the save with restart when down starts"
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn kill_cancels_the_sequence_and_ends_the_failed_start_retries() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_when_down = true);
        h.os.set_no_shipping(true);
        h.launcher.tick().await;
        settle().await;
        assert!(h.launcher.server_statuses()[0].starting, "the first tick starts a save with restart when down");
        tokio::time::sleep(Duration::from_secs(25)).await;
        settle().await;
        assert!(h.launcher.process(0).is_none());
        tokio::time::sleep(Duration::from_secs(500)).await;
        settle().await;
        assert_eq!(h.os.spawned().len(), 4, "the failed start is tried again three times");
        assert!(h.discord().iter().any(|m| m.contains("crashed 3 times")), "{:?}", h.discord());

        // A stop by the user ends the retries.
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_when_down = true);
        h.os.set_no_shipping(true);
        h.launcher.tick().await;
        settle().await;
        h.launcher.kill_server(0).await;
        tokio::time::sleep(Duration::from_secs(500)).await;
        settle().await;
        assert_eq!(h.os.spawned().len(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn requires_restart_file_restarts_with_its_reason() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.start(0).await;
        let file = h.launcher.instance_path(0).join("RequiresRestart.txt");
        let old = SystemTime::from(h.launcher.now() - TimeDelta::minutes(5));
        std::fs::write(&file, "old").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        h.launcher.perform_requires_restart_check();
        settle().await;
        assert!(!file.exists() && h.state(0) == Some(ProcessState::Running), "a stale file is removed");

        let save_file = h.launcher.files().files.server.directory("A").join("RequiresRestart.txt");
        std::fs::write(&save_file, format!("  New mod {}  ", "x".repeat(300))).unwrap();
        let new = SystemTime::from(h.launcher.now() + TimeDelta::seconds(5));
        std::fs::File::options().write(true).open(&save_file).unwrap().set_modified(new).unwrap();
        h.launcher.pause_automatic_restarts(0, TimeDelta::minutes(5), true).await;
        h.launcher.perform_requires_restart_check();
        assert!(save_file.exists(), "the file stays while paused");
        h.launcher.resume_automatic_restarts(0);
        h.launcher.perform_requires_restart_check();
        settle().await;
        assert!(!save_file.exists());
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        let message = h.discord().last().cloned().unwrap();
        assert!(
            message.starts_with("Server Shutdown: New mod xxx") && message.len() == "Server Shutdown: ".len() + 200,
            "{message}"
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn external_ip_changes_are_told() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.notify_external_ip_change = true;
            p.server_name = "Exiles".into();
        });
        h.start(0).await;
        h.ip.set_next("1.1.1.1");
        h.launcher.perform_external_ip_check().await;
        assert!(h.discord().is_empty(), "the first address is no change");
        h.ip.set_next("2.2.2.2");
        h.launcher.perform_external_ip_check().await;
        assert!(h.discord().is_empty(), "checked every 10 minutes");
        advance(10).await;
        h.launcher.perform_external_ip_check().await;
        assert_eq!(h.discord(), ["The external IP address of Exiles changed from 1.1.1.1 to 2.2.2.2"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn connection_info_of_an_instance_or_a_save() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.server_name = "Exiles".into();
            p.game_client_port = 7777;
            p.source_query_port = 27015;
            p.server_password = "secret".into();
        });
        h.ip.set_next("1.2.3.4");
        let text = h.launcher.connection_info(0, None).await;
        let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        assert_eq!(lines[..4], ["Name: Exiles", "IP: 1.2.3.4:7777", "Query: 1.2.3.4:27015", "Password: secret"]);
        assert!(
            lines[4].starts_with("Version: ")
                && lines[4].ends_with(&format!("{})", h.launcher.edition().display_name()))
        );
        let other = ServerProfile { server_name: "Other".into(), game_client_port: 7790, ..ServerProfile::default() };
        let text = h.launcher.connection_info(0, Some(&other)).await;
        assert!(text.contains("Name: Other") && text.contains("1.2.3.4:7790") && !text.contains("Password"), "{text}");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn waiting_starts_share_only_a_successful_check_of_unchanged_lists() {
    local(async {
        for (fail, change, expected) in [(false, false, 1), (true, false, 2), (false, true, 2)] {
            let h = Harness::new(3, auto_update_status::ONLY_ON_START);
            h.save(0, "A", |_| {});
            h.save(1, "B", |_| {});
            h.save(2, "C", |_| {});
            h.mod_list("Mods", &[111, 222]);
            h.steam.set_mods(&[(111, "A", true), (222, "B", true)]);
            h.start(0).await;
            let before = h.steam.detail_requests();
            h.steam.set_no_answer(fail);
            h.steam.delay_details(Duration::from_secs(2));
            let launcher = h.launcher.clone();
            let first = tokio::task::spawn_local(async move { launcher.catapult_server(1).await });
            settle().await;
            let launcher = h.launcher.clone();
            let second = tokio::task::spawn_local(async move { launcher.catapult_server(2).await });
            settle().await;
            assert!(!first.is_finished() && !second.is_finished());
            assert_eq!(h.steam.detail_requests(), before + 1);
            if change {
                h.mod_list("Mods", &[222, 111]);
            }
            first.await.unwrap().unwrap();
            second.await.unwrap().unwrap();
            assert_eq!(h.steam.detail_requests(), before + expected, "fail={fail}, change={change}");
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn start_checks_expire_and_do_not_apply_to_independent_starts() {
    local(async {
        let h = Harness::new(1, auto_update_status::ONLY_ON_START);
        h.save(0, "A", |_| {});
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        assert!(h.launcher.perform_catapult_updates(false).await);
        assert!(h.launcher.perform_catapult_updates(false).await);
        assert_eq!(h.steam.detail_requests(), 2);
        tokio::time::advance(Duration::from_secs(60)).await;
        assert!(h.launcher.perform_catapult_updates(true).await);
        assert_eq!(h.steam.detail_requests(), 3);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn tick_reads_are_shared_across_instances_and_expire_between_rounds() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.save(0, "A", |p| p.server_name = "Old".into());
        h.select(1, "A", "Mods");
        h.mod_list("Mods", &[111]);
        h.launcher.with_reads(|| {
            assert_eq!(h.launcher.tick_profile(0).unwrap().server_name, "Old");
            assert_eq!(h.launcher.instance_mods(0), [111]);
            h.save(0, "A", |p| p.server_name = "New name".into());
            h.mod_list("Mods", &[222]);
            assert_eq!(h.launcher.build_snapshot().servers[1].status.server_name, "Old");
            assert_eq!(h.launcher.instance_mods(1), [111]);
        });
        assert_eq!(h.launcher.build_snapshot().servers[1].status.server_name, "New name");
        assert_eq!(h.launcher.instance_mods(1), [222]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn player_list_deadline_includes_queue_time_and_spares_admin_commands() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.start(0).await;
        *h.watchers.rcon_delay.lock().unwrap() = Duration::from_secs(8);
        let queued = tokio::time::Instant::now();
        tokio::time::advance(Duration::from_secs(3)).await;
        let result = h.launcher.rcon_command_since(0, "ListPlayers", queued).await;
        assert_eq!(result, Err(LauncherError::Io(trebuchet_net::RconError::Timeout.to_string())));
        assert_eq!(queued.elapsed(), Duration::from_secs(5));
        assert!(h.launcher.rcon_command_since(0, "ListPlayers", queued).await.is_err());
        assert!(h.launcher.rcon_command(0, "shutdown").await.is_ok());
        assert_eq!(h.rcon(0), ["ListPlayers", "shutdown"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn empty_update_round_clears_the_wait_without_resolving_a_default_list() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.start(0).await;
        let files = h.launcher.files();
        std::fs::remove_file(files.files.mods.path("Mods")).unwrap();
        h.launcher.state.borrow_mut().update_wait_logged = true;
        h.launcher.state.borrow_mut().next_update_check_utc = h.launcher.now() + TimeDelta::minutes(1);
        h.launcher.perform_periodic_update_check().await;
        assert!(!h.launcher.state.borrow().update_wait_logged);
        assert!(files.files.mods.list().is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn slow_steam_check_runs_once_while_ticks_detect_a_crash() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        h.start(0).await;
        let before = h.steam.detail_requests();
        h.steam.delay_details(Duration::from_secs(30));
        tokio::time::timeout(Duration::from_secs(1), h.launcher.tick()).await.unwrap();
        h.exit(0);
        tokio::time::timeout(Duration::from_secs(1), h.launcher.tick()).await.unwrap();
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Crashed));
        assert_eq!(h.steam.detail_requests(), before + 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_pause_before_the_reserved_restart_runs_keeps_the_server_up() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.start(0).await;
        h.launcher.state.borrow_mut().update_round.insert(0);
        h.launcher.restart_server(0, TimeDelta::zero(), "Update".into());
        h.launcher.pause_automatic_restarts(0, TimeDelta::minutes(5), false).await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running));
        assert!(h.launcher.state.borrow().restarts_pending.is_empty());
        assert!(h.launcher.state.borrow().update_round.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_crash_during_the_last_announcement_cancels_the_whole_round() {
    local(async {
        let h = Harness::new(2, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.save(1, "B", |_| {});
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        h.start(0).await;
        h.start(1).await;
        h.steam.set_mods(&[(111, "Hats", false)]);
        *h.watchers.rcon_delay.lock().unwrap() = Duration::from_secs(5);
        h.launcher.tick().await;
        tokio::time::advance(Duration::from_secs(6)).await;
        settle().await;
        assert_eq!(h.rcon(1).len(), 1);
        h.exit(0);
        h.launcher.tick().await;
        advance(1).await;
        assert_eq!(h.state(0), Some(ProcessState::Crashed));
        assert_eq!(h.state(1), Some(ProcessState::Running));
        assert!(h.launcher.state.borrow().update_round.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn pause_during_announcement_leaves_no_restart_reserved() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        h.start(0).await;
        h.steam.set_mods(&[(111, "Hats", false)]);
        *h.watchers.rcon_delay.lock().unwrap() = Duration::from_secs(10);
        for _ in 0..2 {
            tokio::time::timeout(Duration::from_secs(1), h.launcher.tick()).await.unwrap();
        }
        assert_eq!(h.rcon(0).len(), 1);
        h.launcher.pause_automatic_restarts(0, TimeDelta::minutes(5), false).await;
        advance(1).await;
        assert_eq!(h.state(0), Some(ProcessState::Running));
        assert!(h.launcher.state.borrow().update_round.is_empty());
        assert!(h.launcher.state.borrow().restarts_pending.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn mod_update_round_restarts_together_and_the_first_start_installs() {
    local(async {
        let h = Harness::new(2, auto_update_status::CHECK_FOR_UPDATES);
        h.mod_list("Shared", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        h.save(0, "A", |_| {});
        h.save(1, "B", |_| {});
        h.select(0, "A", "Shared");
        h.select(1, "B", "Shared");
        h.start(0).await;
        h.start(1).await;
        assert!(h.steam.mod_updates().is_empty());
        let mut versions = h.events.resubscribe();
        h.steam.set_mods(&[(111, "Hats", false)]);
        h.launcher.tick().await;
        settle().await;
        let mut checked = false;
        while let Ok(event) = versions.try_recv() {
            if let LauncherEvent::ModVersionsChecked(mods) = event {
                checked = mods.iter().any(|m| m.published_file_id == 111);
            }
        }
        assert!(checked, "the versions of the server mods are published");
        for instance in 0..2 {
            assert_eq!(h.rcon(instance)[0], "broadcast Mod updates found: Hats. The server restarts to install them.");
            assert_eq!(h.state(instance), Some(ProcessState::Stopping));
            assert!(h.launcher.server_statuses()[usize::try_from(instance).unwrap()].in_update_round);
        }
        h.exit(0);
        assert!(h.tick_until(3, |h| h.launcher.process(0).is_none()).await);
        assert!(h.launcher.state.borrow().held_starts.contains(&0), "held until the other server stopped");
        assert!(h.launcher.server_statuses()[0].starting);
        h.exit(1);
        assert!(
            h.tick_until(20, |h| h.state(0) == Some(ProcessState::Running)
                && h.state(1) == Some(ProcessState::Running))
                .await
        );
        assert_eq!(h.steam.mod_updates(), [vec![111]], "the first start installed the update once");
        assert!(h.launcher.state.borrow().update_round.is_empty());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn server_update_round_and_install_before_the_start() {
    local(async {
        let h = Harness::new(2, auto_update_status::CHECK_FOR_UPDATES);
        h.save(0, "A", |_| {});
        h.save(1, "B", |_| {});
        h.start(0).await;
        h.start(1).await;
        assert_eq!(h.steam.server_updates(), 0);
        advance(1).await;
        h.steam.set_builds(200, 2, 100);
        h.launcher.tick().await;
        settle().await;
        assert!(h.launcher.has_server_update());
        assert!(h.launcher.server_statuses()[0].in_update_round);
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert_eq!(h.state(1), Some(ProcessState::Stopping));
        assert!(h.discord().iter().all(|m| m == "Server Shutdown: Game update detected"));
        h.exit(0);
        h.exit(1);
        assert!(
            h.tick_until(20, |h| h.state(0) == Some(ProcessState::Running)
                && h.state(1) == Some(ProcessState::Running))
                .await
        );
        assert_eq!(h.steam.server_updates(), 1);
        assert!(!h.launcher.has_server_update());
        assert_eq!(h.launcher.state.borrow().server_update.rounds_started(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn update_rounds_wait_for_paused_servers_and_failed_checks() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "Hats", true)]);
        h.save(0, "A", |_| {});
        h.select(0, "A", "Mods");
        h.start(0).await;
        h.launcher.pause_automatic_restarts(0, TimeDelta::minutes(30), true).await;
        h.steam.set_mods(&[(111, "Hats", false)]);
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "a paused server waits");
        assert!(h.launcher.server_statuses()[0].update_pending);
        h.steam.set_no_answer(true);
        h.launcher.resume_automatic_restarts(0);
        advance(6).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "no restart without an answer from Steam");
        assert!(!h.launcher.server_statuses()[0].update_pending);
        h.steam.set_no_answer(false);
        advance(1).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping), "a failed check is retried after a minute");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn checks_for_updates_now_and_the_mod_lists_of_the_instances() {
    local(async {
        let h = Harness::new(1, auto_update_status::ONLY_ON_START);
        h.mod_list("Alpha", &[111, 222]);
        h.mod_list("Zclient", &[333]);
        h.steam.set_mods(&[(111, "A", false), (222, "B", true), (333, "C", false)]);
        // A list that was never chosen: the first one is the default.
        let files = h.launcher.files();
        files.files.server.save("A", &ServerProfile::default()).unwrap();
        let save_uri = files.files.server.reference("A").uri();
        let client_uri = files.files.mods.reference("Zclient").uri();
        h.settings.update(|c| {
            c.set_instance_profile(0, &save_uri);
            c.selected_client_modlist = client_uri;
        });
        let mut events = h.events.resubscribe();
        let found = h.launcher.check_for_updates_now().await.unwrap();
        assert_eq!(found, UpdateCheck { succeeded: true, outdated_mods: 2, server_update: false });
        let mut versions = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let LauncherEvent::ModVersionsChecked(mods) = event {
                versions = mods.iter().map(|m| m.published_file_id).collect();
            }
        }
        versions.sort_unstable();
        assert_eq!(versions, [111, 222], "only the mods of the server lists are published");
        let client = files.files.mods.reference("Zclient");
        assert!(h.launcher.has_mod_list_updates(&client));
        h.steam.set_status(SteamStatus::UpdatingMods);
        assert_eq!(h.launcher.check_for_updates_now().await, None, "busy");
        assert_eq!(h.launcher.perform_updates_if_idle().await, None);
        h.steam.set_status(SteamStatus::StandBy);
        assert_eq!(h.launcher.perform_updates_if_idle().await, Some(true));
        let mut updated = h.steam.mod_updates().concat();
        updated.sort_unstable();
        assert_eq!(updated, [111, 333]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_game_client_starts_with_its_save_and_is_watched() {
    local(async {
        let h = Harness::new(0, auto_update_status::NEVER);
        let files = h.launcher.files();
        files.files.client.save("Me", &trebuchet_data::ClientProfile::default()).unwrap();
        let uri = files.files.client.reference("Me").uri();
        h.settings.update(|c| c.selected_client_profile = uri.clone());
        let missing = h.launcher.catapult_client(false, None).await;
        assert!(matches!(missing, Err(LauncherError::ClientBinaryMissing { .. })), "{missing:?}");
        let binary = h.root.join("client").join("ConanSandbox").join("Binaries").join("Win64");
        std::fs::create_dir_all(&binary).unwrap();
        std::fs::write(binary.join(GameEdition::Enhanced.client_bin()), "exe").unwrap();
        h.launcher.catapult_client(false, Some(format!("{uri}/Nope"))).await.unwrap();
        assert!(h.launcher.is_client_running());
        assert_eq!(
            trebuchet_os::links::link_target(&files.paths.primary_junction()).unwrap(),
            Some(files.files.client.directory("Me"))
        );
        let spawned = h.os.spawned();
        assert!(
            spawned[0].arguments.starts_with("-modlist=\"") && spawned[0].arguments.ends_with("\" -continuesession")
        );
        h.launcher.kill_client().await;
        assert!(h.tick_until(3, |h| !h.launcher.is_client_running()).await, "the killed client is removed");

        // The list given with the start counts, not the one selected meanwhile.
        for name in ["Clicked", "Selected"] {
            files.files.mods.save(name, &Default::default()).unwrap();
        }
        let list = |name: &str| files.files.mods.reference(name).uri();
        h.settings.update(|c| c.selected_client_modlist = list("Selected"));
        h.launcher.catapult_client_with(false, None, Some(list("Clicked"))).await.unwrap();
        let started = h.launcher.state.borrow().client_mod_list.as_ref().map(|(list, _)| list.name.clone());
        assert_eq!(started.as_deref(), Some("Clicked"));
        h.launcher.kill_client().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn discovery_shares_one_snapshot_and_rejects_stale_client_paths() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.launcher.tick().await;
        assert_eq!(h.os.snapshots(), 1);
        h.launcher.tick().await;
        assert_eq!(h.os.snapshots(), 2);
        let bin = h.launcher.edition().client_bin();
        let pid = h.os.add_process(bin, Some(h.root.join("client").join(bin)));
        let mut stale = h.launcher.discovery_snapshot(true, true);
        stale[0].executable = Some(h.root.join("client").join("old").join(bin));
        h.launcher.find_existing_client(&stale);
        assert!(!h.launcher.is_client_running());
        let gone = h.launcher.discovery_snapshot(true, true);
        h.os.exit(pid);
        h.launcher.find_existing_client(&gone);
        assert!(!h.launcher.is_client_running());
    })
    .await;
}

/// The game crashed and its crash window stays open: the snapshot shows it and `Kill` closes it, not the crash
/// window of another install.
#[tokio::test(start_paused = true)]
async fn kill_closes_the_crash_window_the_crashed_game_left() {
    local(async {
        let h = Harness::new(0, auto_update_status::NEVER);
        let engine = h.root.join("client").join("Engine").join("Binaries").join("Win64");
        let window = h.os.add_process("CrashReportClient.exe", Some(engine.join("CrashReportClient.exe")));
        let other = h.os.add_process("CrashReportClient.exe", Some(h.root.join("other").join("CrashReportClient.exe")));
        h.launcher.tick().await;
        assert!(h.launcher.build_snapshot().client_crash_window, "the crash window counts as the game");
        h.launcher.kill_client().await;
        assert!(!h.os.alive(window));
        assert!(h.os.alive(other), "the crash window of another install stays");
        assert!(!h.launcher.build_snapshot().client_crash_window);
        h.launcher.tick().await;
        assert!(!h.launcher.build_snapshot().client_crash_window);
    })
    .await;
}

/// The game ends and its log ends with a crash: the reason is sent once, an ordinary end sends nothing.
#[tokio::test(start_paused = true)]
async fn a_crash_of_the_game_is_reported_from_its_log() {
    local(async {
        let mut h = Harness::new(0, auto_update_status::NEVER);
        let files = h.launcher.files();
        files.files.client.save("Me", &trebuchet_data::ClientProfile::default()).unwrap();
        let uri = files.files.client.reference("Me").uri();
        h.settings.update(|c| c.selected_client_profile = uri);
        let binary = h.root.join("client").join("ConanSandbox").join("Binaries").join("Win64");
        std::fs::create_dir_all(&binary).unwrap();
        std::fs::write(binary.join(GameEdition::Enhanced.client_bin()), "exe").unwrap();
        let logs = h.root.join("client").join("ConanSandbox").join("Saved").join("Logs");

        let crashes = |h: &mut Harness| {
            let mut found = Vec::new();
            while let Ok(event) = h.events.try_recv() {
                if let LauncherEvent::GameCrashed(crash) = event {
                    found.push(crash);
                }
            }
            found
        };
        for (log, crashed) in [
            ("[2026.12.11-15.30.00:000][  0]LogExit: Exiting.\n", false),
            (
                "[2026.12.11-15.17.17:386][  0]LogWindows: Error: === Critical error: ===\n\
                 [2026.12.11-15.17.17:386][  0]LogWindows: Error: Fatal error: [File:X.cpp] [Line: 1]\n\
                 [2026.12.11-15.17.17:386][  0]LogWindows: Error: ObjectSerializationError: Serial size mismatch\n\
                 [2026.12.11-15.17.17:386][  0]LogWindows: Error: [Callstack] 0x0 Game.exe!UnknownFunction []\n",
                true,
            ),
        ] {
            h.launcher.catapult_client(false, None).await.unwrap();
            assert!(h.launcher.is_client_running());
            std::fs::create_dir_all(&logs).unwrap();
            std::fs::write(logs.join("ConanSandbox.log"), log).unwrap();
            let _ = crashes(&mut h);
            h.launcher.kill_client().await;
            assert!(h.tick_until(3, |h| !h.launcher.is_client_running()).await);
            // The log is read off the tick.
            for _ in 0..20 {
                tokio::task::yield_now().await;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let found = crashes(&mut h);
            if crashed {
                assert_eq!(found.len(), 1, "one report");
                assert_eq!(found[0].reason, ["ObjectSerializationError: Serial size mismatch"]);
                assert_eq!(found[0].kind, crate::game_crash::CrashKind::DataMismatch);
            } else {
                assert!(found.is_empty(), "an ordinary end is no crash: {found:?}");
            }
        }
    })
    .await;
}

/// The server refused the game for its mods: the list of the server in the log is compared with the list the game
/// was started with, even when the list changed meanwhile.
#[tokio::test(start_paused = true)]
async fn a_refusal_for_mods_is_compared_with_the_list_of_the_start() {
    local(async {
        let mut h = Harness::new(0, auto_update_status::NEVER);
        let files = h.launcher.files();
        files.files.client.save("Me", &trebuchet_data::ClientProfile::default()).unwrap();
        let uri = files.files.client.reference("Me").uri();
        let workshop = files.paths.workshop_folder();
        for id in ["111", "222", "333"] {
            let folder = workshop.join("440900").join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("m.pak"), "pak").unwrap();
        }
        let list = trebuchet_data::ModListProfile { modlist: vec!["333".into(), "111".into(), "222".into()] };
        files.files.mods.save("L", &list).unwrap();
        let list_uri = files.files.mods.reference("L").uri();
        h.settings.update(|c| {
            c.selected_client_profile = uri;
            c.selected_client_modlist = list_uri;
        });
        let binary = h.root.join("client").join("ConanSandbox").join("Binaries").join("Win64");
        std::fs::create_dir_all(&binary).unwrap();
        std::fs::write(binary.join(GameEdition::Enhanced.client_bin()), "exe").unwrap();
        let logs = h.root.join("client").join("ConanSandbox").join("Saved").join("Logs");

        h.launcher.catapult_client(false, None).await.unwrap();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("ConanSandbox.log"),
            "LogNet: NetConnection::Close() [PendingNetDriver] [NoPC] [No Owner] from NMT_Failure ModMismatch: \
             One (111), Two (222), Three (333)\n",
        )
        .unwrap();
        files.files.mods.save("L", &trebuchet_data::ModListProfile::default()).unwrap();
        while h.events.try_recv().is_ok() {}
        h.launcher.kill_client().await;
        assert!(h.tick_until(3, |h| !h.launcher.is_client_running()).await);
        for _ in 0..20 {
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut found = Vec::new();
        while let Ok(event) = h.events.try_recv() {
            if let LauncherEvent::ModMismatch(mismatch) = event {
                found.push(mismatch);
            }
        }
        assert_eq!(found.len(), 1, "one report");
        assert_eq!(found[0].list.name, "L");
        let moved: Vec<(u64, usize, usize)> =
            found[0].difference.moved.iter().map(|(m, here, there)| (m.workshop_id, *here, *there)).collect();
        assert_eq!(moved, [(333, 1, 3)], "Three stood first at the start");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn rcon_test_messages_and_broadcasts() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.save(0, "A", |p| p.rcon_broadcast_method = 1);
        h.save(1, "B", |p| p.enable_rcon = false);
        h.start(0).await;
        h.start(1).await;
        let results = h.launcher.send_rcon_test_message("A", "Hi {instance}").await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command, "server Hi 0");
        assert!(results[0].rcon_connected && results[0].error.is_none());
        let results = h.launcher.send_rcon_test_message("B", "Hi").await;
        assert!(!results[0].rcon_connected);
        assert!(h.launcher.broadcast_message(1, "only discord", None, "", true, true).await, "Discord still works");
        h.watchers.set_rcon_fails(true);
        let notifier_count = h.discord().len();
        assert!(!h.launcher.broadcast_message(0, "x", None, "", true, false).await);
        assert_eq!(h.discord().len(), notifier_count);
        assert!(!h.launcher.broadcast_message(0, "  ", None, "", true, true).await);
        assert!(matches!(h.launcher.rcon_command(1, "x").await, Err(LauncherError::NotRunning(1))));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_snapshot_shows_servers_and_goes_down_states() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.save(0, "A", |p| p.server_name = "Exiles".into());
        h.start(0).await;
        h.online(0, 5);
        h.refresh().await;
        let snapshot = h.launcher.build_snapshot();
        assert_eq!(snapshot.servers.len(), 2);
        let first = &snapshot.servers[0];
        assert_eq!(first.status.save_name, "A");
        assert_eq!(first.status.server_name, "Exiles");
        assert!(first.status.installed && first.online && first.status.players == 5);
        assert!(first.stats.is_some_and(|s| s.memory > 0));
        assert!(snapshot.servers[1].status.state.is_none() && snapshot.any_server_running);
        let _guard = h.launcher.going_down_for_test(0);
        assert!(h.launcher.server_statuses()[0].going_down_now);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn failed_mod_updates_are_not_retried_until_the_outdated_mods_change() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.mod_list("Mods", &[111, 222]);
        h.steam.set_mods(&[(111, "Broken", false), (222, "Fine", true)]);
        h.steam.set_update_fixes_mods(false);
        h.save(0, "A", |_| {});
        h.select(0, "A", "Mods");
        h.start(0).await;
        assert_eq!(h.steam.mod_updates(), [vec![111]], "the pre-launch update tried the outdated mod");
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "no restart for an update that failed");
        assert!(!h.launcher.server_statuses()[0].update_pending);
        h.steam.set_mods(&[(111, "Broken", false), (222, "Fine", false)]);
        advance(6).await;
        h.launcher.tick().await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping), "other outdated mods: both are tried again");
        assert_eq!(h.rcon(0)[0], "broadcast Mod updates found: Broken, Fine. The server restarts to install them.");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn mods_of_running_servers_are_left_for_their_restart() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.mod_list("Mods", &[111]);
        h.mod_list("Other", &[222]);
        h.save(0, "A", |_| {});
        h.select(0, "A", "Mods");
        h.start(0).await;
        assert!(h.launcher.update_mods(vec![111, 222]).await);
        assert_eq!(h.steam.mod_updates(), [vec![222]]);
        assert!(h.launcher.update_mods(vec![111]).await);
        assert_eq!(h.steam.mod_updates().len(), 1, "nothing left to update");
        assert!(!h.launcher.verify_files().await, "refused while a server runs");
    })
    .await;
}

// The report says what waits and what failed, so the window can show it (a click looked like nothing happened).
#[tokio::test(start_paused = true)]
async fn a_mod_update_reports_what_waits_and_what_failed() {
    local(async {
        let h = Harness::new(2, auto_update_status::NEVER);
        h.mod_list("Mods", &[111]);
        h.mod_list("Other", &[222, 333, 444]);
        h.steam.set_mods(&[(111, "Busy", false), (222, "Fine", false), (333, "Broken", false), (444, "Done", true)]);
        h.steam.set_mod_update_failures(&[333]);
        h.save(0, "A", |_| {});
        h.select(0, "A", "Mods");
        h.start(0).await;

        let report = h.launcher.update_mods_report(vec![111, 222, 333, 444, 222]).await;
        assert!(report.ran());
        assert_eq!(report.requested, [111, 222, 333, 444], "each mod once");
        assert_eq!(report.skipped_running, [111], "left for the restart of the server");
        assert_eq!(h.steam.mod_updates(), [vec![222, 333, 444]]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!((report.failed[0].id, report.failed[0].reason.as_str()), (333, "CDN refused"));
        assert_eq!(report.updated, [222, 444]);
        assert!(report.skipped_client.is_empty() && report.error.is_none());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn stopping_sequence_with_webhook_rest_and_wait_offline() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.server_name = "Exiles".into();
            p.discord_bot_name = "{servername} bot".into();
            p.stopping_sequence.actions = vec![
                SequenceAction::DiscordWebhook(DiscordWebhookAction {
                    message: "{servername} goes down: {Reason}".into(),
                    discord_web_hook: WEBHOOK.into(),
                    cancel_on_failure: true,
                }),
                SequenceAction::RestRequest(RestRequestAction {
                    url: "http://localhost/down".into(),
                    body: "{\"server\":\"{servername}\"}".into(),
                    cancel_on_failure: true,
                    ..Default::default()
                }),
                SequenceAction::MainAction(SavedMainAction {}),
                SequenceAction::WaitOffline(WaitOfflineAction::default()),
                SequenceAction::Broadcast(BroadcastAction {
                    message: "{servername} is down".into(),
                    send_rcon: false,
                    ..Default::default()
                }),
            ];
        });
        h.start(0).await;
        let launcher = h.launcher.clone();
        let stop = tokio::task::spawn_local(async move { launcher.close_server(0, Some("Maintenance".into())).await });
        settle().await;
        assert_eq!(
            h.notifier.sequence_messages(),
            [(WEBHOOK.to_string(), "Exiles goes down: Maintenance".to_string())]
        );
        assert_eq!(h.rest.requests()[0].body, "{\"server\":\"Exiles\"}");
        assert_eq!(h.state(0), Some(ProcessState::Stopping), "the main action stopped it");
        assert!(h.launcher.server_statuses()[0].sequence_running && h.launcher.server_statuses()[0].going_down_now);
        h.exit(0);
        h.refresh().await;
        h.launcher.clean_stopped_processes();
        assert!(h.launcher.process(0).is_some(), "a stopped server stays listed while its sequence runs");
        tokio::time::sleep(Duration::from_secs(1)).await;
        settle().await;
        assert!(stop.is_finished());
        let sent = h.notifier.sent();
        assert_eq!(sent.last().unwrap().1, "Exiles is down");
        assert_eq!(sent.last().unwrap().2.as_deref(), Some("Exiles bot"), "the bot name is expanded");
        h.launcher.clean_stopped_processes();
        assert!(h.launcher.process(0).is_none());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_start_that_cannot_spawn_cleans_up() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.os.set_spawn_error(true);
        let started = h.launcher.catapult_server(0).await;
        assert!(matches!(started, Err(LauncherError::Io(_))), "{started:?}");
        {
            let state = h.launcher.state.borrow();
            assert!(state.launching.is_empty() && state.starting_processes.is_empty() && state.servers.is_empty());
        }
        assert!(!h.launcher.is_anything_running_or_starting());
        assert!(h.launcher.catapult_server_process_of(0).await.is_err());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_action_with_cancel_on_failure_keeps_the_server_running() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.stopping_sequence.actions = vec![
                SequenceAction::RestRequest(RestRequestAction {
                    url: "http://localhost/down".into(),
                    cancel_on_failure: true,
                    ..Default::default()
                }),
                SequenceAction::MainAction(SavedMainAction {}),
            ];
        });
        h.start(0).await;
        h.rest.set_status(500);
        h.launcher.close_server(0, None).await;
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Running), "the sequence ended before its main action");
        assert!(!h.launcher.server_statuses()[0].sequence_running);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn updates_are_checked_every_update_check_frequency() {
    local(async {
        let h = Harness::new(1, auto_update_status::CHECK_FOR_UPDATES);
        h.mod_list("Mods", &[111]);
        h.steam.set_mods(&[(111, "A", true)]);
        h.save(0, "A", |_| {});
        h.select(0, "A", "Mods");
        h.start(0).await;
        let before = h.steam.detail_requests();
        h.launcher.tick().await;
        h.launcher.tick().await;
        advance(4).await;
        h.launcher.tick().await;
        assert_eq!(h.steam.detail_requests(), before + 1, "one check per 5 minutes");
        advance(1).await;
        h.launcher.tick().await;
        assert_eq!(h.steam.detail_requests(), before + 2);
        h.steam.set_status(SteamStatus::UpdatingMods);
        advance(6).await;
        h.launcher.tick().await;
        assert_eq!(h.steam.detail_requests(), before + 2, "no check while Steam downloads");
    })
    .await;
}

/// Two starts of the game at once (a double click, the window and the bot) launch it once, and the process scan of the
/// tick leaves the game to the start that launches it.
#[tokio::test(start_paused = true)]
async fn a_second_client_start_while_the_game_launches_does_nothing() {
    local(async {
        let h = Harness::new(0, auto_update_status::NEVER);
        let files = h.launcher.files();
        files.files.client.save("Me", &trebuchet_data::ClientProfile::default()).unwrap();
        let uri = files.files.client.reference("Me").uri();
        h.settings.update(|c| c.selected_client_profile = uri);
        let binary = h.root.join("client").join("ConanSandbox").join("Binaries").join("Win64");
        std::fs::create_dir_all(&binary).unwrap();
        std::fs::write(binary.join(FILE_CLIENT_BE_BIN), "exe").unwrap();
        // With BattlEye the start waits for the game process behind the launcher.
        let launcher = h.launcher.clone();
        let first = tokio::task::spawn_local(async move { launcher.catapult_client(true, None).await });
        settle().await;
        assert!(!first.is_finished() && h.launcher.is_anything_running_or_starting());
        h.launcher.catapult_client(true, None).await.unwrap();
        assert_eq!(h.os.spawned().len(), 1, "the second start launches nothing");
        let game_bin = GameEdition::Enhanced.client_bin();
        let game = h.os.add_process(game_bin, Some(binary.join(game_bin)));
        h.launcher.find_existing_client(&h.launcher.discovery_snapshot(true, false));
        assert!(!h.launcher.is_client_running(), "the scan leaves the game to its start");
        tokio::time::sleep(Duration::from_millis(200)).await;
        settle().await;
        first.await.unwrap().unwrap();
        assert_eq!(h.launcher.state.borrow().client.as_ref().map(|c| c.pid()), Some(game));
        assert!(!h.launcher.state.borrow().client_launching);
        assert_eq!(h.os.spawned().len(), 1);
    })
    .await;
}

/// A start while the starting sequence of the instance runs leaves the launch to the main action of the sequence.
#[tokio::test(start_paused = true)]
async fn a_start_during_the_starting_sequence_leaves_the_launch_to_it() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| {
            p.starting_sequence.actions = vec![
                SequenceAction::Wait(WaitAction { wait_time: TimeSpan::from_minutes(1), skip_if_no_players: false }),
                SequenceAction::MainAction(SavedMainAction {}),
            ];
        });
        let launcher = h.launcher.clone();
        let sequence = tokio::task::spawn_local(async move { launcher.catapult_server(0).await });
        settle().await;
        assert!(h.launcher.server_statuses()[0].sequence_running);
        h.launcher.catapult_server(0).await.unwrap();
        assert!(h.os.spawned().is_empty() && h.launcher.process(0).is_none(), "the second start launches nothing");
        tokio::time::sleep(Duration::from_secs(61)).await;
        settle().await;
        sequence.await.unwrap().unwrap();
        assert_eq!(h.os.spawned().len(), 1, "the main action of the sequence launched it");
        assert!(h.launcher.process(0).is_some() && !h.launcher.server_statuses()[0].sequence_running);
    })
    .await;
}

/// A stop by hand while a restart takes the server down: the server stays down.
#[tokio::test(start_paused = true)]
async fn a_stop_during_the_shutdown_of_a_restart_keeps_the_server_down() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |p| p.restart_when_down = true);
        h.start(0).await;
        h.launcher.restart_server_manual(0, None).await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping));
        assert!(h.server(0).request_restart());
        h.launcher.close_server(0, None).await;
        assert!(!h.server(0).request_restart(), "the restart is called off");
        h.exit(0);
        assert!(
            h.tick_until(10, |h| h.launcher.process(0).is_none()
                && h.launcher.state.borrow().shutdown_tasks.is_empty())
                .await
        );
        assert!(!h.tick_until(10, |h| h.os.spawned().len() > 1).await, "not started again");

        // The same with a timed stop.
        h.start(0).await;
        h.launcher.restart_server_manual(0, None).await;
        h.launcher.close_server_in(0, TimeDelta::zero(), None).await;
        assert!(!h.server(0).request_restart());
    })
    .await;
}

/// The clock on the day summer time begins in Central Europe: 2026-03-29 02:00 local becomes 03:00 (01:00 UTC).
struct SpringForwardClock(DateTime<Utc>);

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text).expect("valid time").with_timezone(&Utc)
}

impl Clock for SpringForwardClock {
    fn now_utc(&self) -> DateTime<Utc> {
        self.0
    }

    fn utc_to_local(&self, time: DateTime<Utc>) -> chrono::NaiveDateTime {
        let hours = if time < utc("2026-03-29T01:00:00Z") { 1 } else { 2 };
        (time + TimeDelta::hours(hours)).naive_utc()
    }

    fn local_to_utc(&self, local: chrono::NaiveDateTime) -> DateTime<Utc> {
        let summer = (local - TimeDelta::hours(2)).and_utc();
        if summer >= utc("2026-03-29T01:00:00Z") { summer } else { (local - TimeDelta::hours(1)).and_utc() }
    }
}

/// On the day the clocks change, today starts at local midnight (23:00 UTC), not 14 h before 14:00 local.
#[tokio::test]
async fn the_starts_of_today_begin_at_local_midnight_when_the_clocks_change() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let (mut deps, _settings, _fakes) = fake_deps(dir.path(), 1, auto_update_status::NEVER);
    deps.clock = Arc::new(SpringForwardClock(utc("2026-03-29T12:00:00Z")));
    let (events, _) = broadcast::channel(16);
    let (snapshot, _) = watch::channel(Arc::new(LauncherSnapshot::default()));
    let (launcher, _state_events) = Launcher::new(deps, events, snapshot);
    launcher.state.borrow_mut().start_dates = vec![
        // 23:30 local the evening before, and 01:30 local today (still winter time).
        StartDate { instance: 0, date: utc("2026-03-28T22:30:00Z") },
        StartDate { instance: 0, date: utc("2026-03-29T00:30:00Z") },
    ];
    assert_eq!(launcher.start_count_today(0), 1);
}

/// A crashed server whose process still runs is killed when first seen and then every 30 s, not with every tick.
#[tokio::test(start_paused = true)]
async fn a_crashed_server_that_still_runs_is_killed_every_thirty_seconds() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.start(0).await;
        let pid = h.server(0).pid();
        h.os.set_kill_ignored(true);
        h.server(0).set_zombie_settings(true, 30);
        h.os.set_responding(pid, false);
        tokio::time::advance(Duration::from_secs(31)).await;
        h.refresh().await;
        assert_eq!(h.state(0), Some(ProcessState::Crashed));
        assert_eq!(h.os.kills().len(), 1, "the zombie check killed it");
        for _ in 0..5 {
            h.launcher.clean_stopped_processes();
            settle().await;
        }
        assert_eq!(h.os.kills().len(), 2, "killed once more when first seen");
        assert!(h.launcher.process(0).is_some(), "listed until it is gone");
        tokio::time::advance(Duration::from_secs(30)).await;
        h.launcher.clean_stopped_processes();
        settle().await;
        assert_eq!(h.os.kills().len(), 3, "and again after 30 s");
    })
    .await;
}

/// The watcher of a started server counts from the start of its process: a `RequiresRestart.txt` written while the
/// launcher still looked for the process is not stale.
#[tokio::test(start_paused = true)]
async fn the_watcher_of_a_started_server_counts_from_its_process_start() {
    local(async {
        let h = Harness::new(1, auto_update_status::NEVER);
        h.save(0, "A", |_| {});
        h.os.set_no_shipping(true);
        let launched = h.launcher.now();
        let launcher = h.launcher.clone();
        let start = tokio::task::spawn_local(async move { launcher.catapult_server(0).await });
        settle().await;
        assert_eq!(h.os.spawned().len(), 1);
        tokio::time::advance(Duration::from_secs(5)).await;
        // The shipping process started a second after the proxy and is found late.
        let shipping = h.launcher.files().paths.instance_internal_binary(0);
        let process_start = launched + TimeDelta::seconds(1);
        h.os.add_process_started(FILE_SERVER_BIN, Some(shipping), SystemTime::from(process_start));
        tokio::time::sleep(Duration::from_millis(200)).await;
        settle().await;
        start.await.unwrap().unwrap();
        assert_eq!(h.server(0).start_utc(), process_start);
        let file = h.launcher.instance_path(0).join("RequiresRestart.txt");
        std::fs::write(&file, "early").unwrap();
        let written = SystemTime::from(launched + TimeDelta::seconds(3));
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(written).unwrap();
        h.launcher.perform_requires_restart_check();
        settle().await;
        assert_eq!(h.state(0), Some(ProcessState::Stopping), "written after the process started: not stale");
    })
    .await;
}
