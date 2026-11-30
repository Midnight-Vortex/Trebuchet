//! The tick every 2 s with the watchdog of the original (port of `Services/LauncherTickLoop.cs` and the timer of
//! `ViewModels/TrebuchetApp.cs`): the next tick starts 2 s after the previous one ended; a tick that does not end
//! within 2 minutes is skipped until it ends, so ticks never run twice at once and never pile up. The watchdogs of
//! the window (restart after 10 minutes of a hung tick, crash window after 30 failed ticks) are reported as events.

use crate::launcher::Launcher;
use crate::snapshot::LauncherEvent;
use std::rc::Rc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};

/// Time between the end of a tick and the start of the next one (`DefaultInterval`).
pub const TICK_INTERVAL: Duration = Duration::from_secs(2);
/// A tick that does not end within this time is skipped until it does (`DefaultTimeout`).
pub const TICK_TIMEOUT: Duration = Duration::from_secs(120);
/// The window restarts Trebuchet when a tick hangs this long (`HungTickRestart`).
pub const HUNG_TICK_RESTART: Duration = Duration::from_secs(600);
/// The window shows its crash window after this many failed ticks in a row.
pub const MAX_FAILED_TICKS: u32 = 30;

/// Counters of the loop (`Started`, `Failed`, `Skipped`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickCounters {
    pub started: u64,
    pub failed: u64,
    pub skipped: u64,
}

/// Ticks until `stop` is cancelled (`RunAsync`). Never fails. After every round the system is kept awake while a
/// server runs and the GUI asked for it.
pub async fn run_tick_loop(launcher: Rc<Launcher>, stop: CancellationToken) -> TickCounters {
    let mut counters = TickCounters::default();
    let mut running: Option<tokio::task::JoinHandle<()>> = None;
    let mut hung_since = None;
    let mut failures_in_a_row = 0u32;
    while !stop.is_cancelled() {
        if running.as_ref().is_some_and(|tick| !tick.is_finished()) {
            // Still hung: skipped, never a second tick next to it.
            counters.skipped += 1;
            if let Some(since) = hung_since {
                let _ = launcher.events.send(LauncherEvent::TickHung { since_utc: since });
            }
        } else {
            if let Some(finished) = running.take() {
                warn!("Launcher tick completed late, ticking again");
                hung_since = None;
                report(&launcher, finished.await, &mut failures_in_a_row, &mut counters);
            }
            counters.started += 1;
            let tick_launcher = launcher.clone();
            let mut tick = tokio::task::spawn_local(async move { tick_launcher.tick().await });
            tokio::select! {
                () = stop.cancelled() => break,
                result = tokio::time::timeout(TICK_TIMEOUT, &mut tick) => match result {
                    Ok(result) => report(&launcher, result, &mut failures_in_a_row, &mut counters),
                    Err(_) => {
                        error!("Launcher tick did not complete within {} s, it is skipped until it does", TICK_TIMEOUT.as_secs());
                        let since = launcher.now() - chrono::TimeDelta::from_std(TICK_TIMEOUT).unwrap_or_default();
                        hung_since = Some(since);
                        let _ = launcher.events.send(LauncherEvent::TickHung { since_utc: since });
                        running = Some(tick);
                    }
                }
            }
        }
        let keep_awake = launcher.keep_awake.get() && launcher.is_any_server_running();
        trebuchet_os::power::keep_awake(keep_awake);
        tokio::select! {
            () = stop.cancelled() => break,
            () = tokio::time::sleep(TICK_INTERVAL) => {}
        }
    }
    trebuchet_os::power::keep_awake(false);
    counters
}

fn report(
    launcher: &Launcher,
    result: Result<(), tokio::task::JoinError>,
    failures_in_a_row: &mut u32,
    counters: &mut TickCounters,
) {
    match result {
        Ok(()) => *failures_in_a_row = 0,
        Err(e) => {
            counters.failed += 1;
            *failures_in_a_row += 1;
            error!("Launcher tick failed ({} in a row): {e}", failures_in_a_row);
            let _ = launcher
                .events
                .send(LauncherEvent::TickFailed { in_a_row: *failures_in_a_row, message: e.to_string() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::Launcher;
    use crate::testing::fake_deps;
    use std::sync::Arc;
    use tokio::sync::{broadcast, watch};
    use trebuchet_data::config::auto_update_status;

    #[tokio::test(start_paused = true)]
    async fn ticks_every_two_seconds_until_stopped() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let dir = tempfile::tempdir().unwrap();
                let (deps, _settings, _fakes) = fake_deps(dir.path(), 0, auto_update_status::NEVER);
                let (events, _receiver) = broadcast::channel(16);
                let (snapshot, mut snapshots) = watch::channel(Arc::new(crate::LauncherSnapshot::default()));
                let (launcher, _state_events) = Launcher::new(deps, events, snapshot);
                let stop = CancellationToken::new();
                let tick_loop = tokio::task::spawn_local(run_tick_loop(launcher.clone(), stop.clone()));
                tokio::time::sleep(Duration::from_secs(9)).await;
                stop.cancel();
                let counters = tick_loop.await.unwrap();
                assert_eq!(counters.started, 5, "at 0, 2, 4, 6 and 8 s");
                assert_eq!((counters.failed, counters.skipped), (0, 0));
                assert!(snapshots.has_changed().unwrap());
                assert_eq!(snapshots.borrow_and_update().ticks, 5);
            })
            .await;
    }
}
