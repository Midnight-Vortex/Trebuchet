//! One Steam operation at a time, its cancellation, and the progress shown in the GUI.
//!
//! Port of `TrebuchetLib/SteamStatus.cs`, `Steam.EnterStatus`/`CancelOperation`/`StatusChanged`,
//! `DepotDownloader/Progress.cs` and `TrebuchetLib/Services/Progress.cs` (with `SetTemporaryProgress`/`RestoreProgress`).

use crate::backend::{ProgressEvent, ProgressSink};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// What Steam is busy with (`SteamStatus` of the C# version, same numbers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum SteamStatus {
    /// Nothing runs; a new operation may start.
    #[default]
    StandBy = 0,
    /// Declared like in the C# version, where no operation enters it either.
    QueryingModDetails = 1,
    UpdatingServers = 2,
    UpdatingMods = 3,
}

/// A second operation while one runs (`OperationCanceledException("Operation is already on going")` in C#).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StatusError {
    #[error("Operation is already on going")]
    AlreadyOnGoing,
    /// `StandBy` is no operation (`ArgumentException` in C#).
    #[error("StandBy is not an operation")]
    NotAnOperation,
}

#[derive(Debug, Default)]
struct GateState {
    status: SteamStatus,
    cancel: Option<CancellationToken>,
}

/// Lets one Steam operation run at a time (`Steam.EnterStatus`, `Steam.CancelOperation`, `Steam.StatusChanged`).
#[derive(Debug)]
pub struct OperationGate {
    state: Mutex<GateState>,
    status_tx: watch::Sender<SteamStatus>,
}

impl Default for OperationGate {
    fn default() -> Self {
        Self::new()
    }
}

impl OperationGate {
    /// Idle (`StandBy`).
    pub fn new() -> Self {
        Self { state: Mutex::new(GateState::default()), status_tx: watch::channel(SteamStatus::StandBy).0 }
    }

    /// Current status (`Steam.Status`).
    pub fn status(&self) -> SteamStatus {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).status
    }

    /// Status changes for the GUI (`Steam.StatusChanged`).
    pub fn subscribe(&self) -> watch::Receiver<SteamStatus> {
        self.status_tx.subscribe()
    }

    /// Starts an operation (`Steam.EnterStatus`). Fails while another one runs. The status goes back to
    /// `StandBy` when the returned guard is dropped.
    pub fn enter(&self, status: SteamStatus) -> Result<OperationGuard<'_>, StatusError> {
        if status == SteamStatus::StandBy {
            return Err(StatusError::NotAnOperation);
        }
        let token = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.status != SteamStatus::StandBy {
                return Err(StatusError::AlreadyOnGoing);
            }
            let token = CancellationToken::new();
            state.status = status;
            state.cancel = Some(token.clone());
            token
        };
        self.status_tx.send_replace(status);
        Ok(OperationGuard { gate: self, token })
    }

    /// Cancels the running operation, if any (`Steam.CancelOperation`, the Cancel button of the Steam widget).
    pub fn cancel_operation(&self) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.status == SteamStatus::StandBy {
            return;
        }
        if let Some(token) = &state.cancel {
            token.cancel();
        }
    }

    fn leave(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.status = SteamStatus::StandBy;
            state.cancel = None;
        }
        self.status_tx.send_replace(SteamStatus::StandBy);
    }
}

/// The running operation; dropping it ends the operation (the `DisposableAction` of `Steam.EnterStatus`).
#[derive(Debug)]
pub struct OperationGuard<'a> {
    gate: &'a OperationGate,
    token: CancellationToken,
}

impl OperationGuard<'_> {
    /// Cancelled by [`OperationGate::cancel_operation`].
    pub fn token(&self) -> &CancellationToken {
        &self.token
    }
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        self.gate.leave();
    }
}

/// Download progress (`DepotDownloader.Progress`): bytes of one workshop item when `published_id` is set,
/// otherwise of the whole download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SteamProgress {
    pub current: u64,
    pub total: u64,
    pub published_id: u64,
}

impl SteamProgress {
    /// `Progress.Empty`.
    pub const EMPTY: Self = Self { current: 0, total: 0, published_id: 0 };

    /// `Progress.IsFile`: progress of one workshop item.
    pub fn is_file(&self) -> bool {
        self.published_id != 0
    }

    /// Done part between 0 and 1, `None` while the total is unknown.
    pub fn fraction(&self) -> Option<f64> {
        (self.total > 0).then(|| (self.current as f64 / self.total as f64).clamp(0.0, 1.0))
    }
}

/// Receives [`SteamProgress`] reports.
pub type SteamProgressSink = Arc<dyn Fn(SteamProgress) + Send + Sync>;

#[derive(Default)]
struct HubState {
    main: Option<SteamProgressSink>,
    temporary: Option<SteamProgressSink>,
    last: SteamProgress,
    /// What the running operation did so far, for the GUI (see [`ProgressView`]).
    view: ProgressView,
    speed: SpeedState,
    /// Number of the running operation: reports of an older one (a chunk task that outlived it) are dropped.
    operation: u64,
}

/// How long the speed is measured before it is shown again.
const SPEED_WINDOW: Duration = Duration::from_secs(1);
/// Without new bytes for this long the speed shows 0 (a stalled download kept its last rate before).
const SPEED_STALE: Duration = Duration::from_secs(3);

/// The speed is the bytes that came over the network ([`ProgressEvent::Downloaded`]), not the done bytes: those
/// also hold chunks copied from the old file and files kept after the check, which would show a download rate that
/// never went over the line.
#[derive(Debug, Default)]
struct SpeedState {
    /// Bytes from the network since the operation began (only goes up).
    network: u64,
    /// Start of the window the speed is measured over: when, and the network bytes then.
    from: Option<(Instant, u64)>,
    /// When bytes last came in.
    advanced_at: Option<Instant>,
}

/// Everything the GUI shows of the running download (the Steam card and the rows of the mod lists, like the old
/// Trebuchet did): the whole download, each mod, how many mods and the speed. Cleared when an operation starts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProgressView {
    /// The whole download (`published_id` 0).
    pub global: SteamProgress,
    /// Each workshop item of a mod update that reported progress, by id.
    pub items: HashMap<u64, SteamProgress>,
    /// The items that finished (installed and recorded), not only reached their size.
    pub finished: HashSet<u64>,
    /// The items that failed (after the fallback too): no longer under way, not done.
    pub failed: HashSet<u64>,
    /// How many mods the update downloads (0 for a server update).
    pub mods_total: usize,
    /// Bytes per second over the last second, `None` until measured, 0 after a few seconds without new bytes.
    pub bytes_per_second: Option<f64>,
}

/// The part an item under way shows at most: the rest comes when it is installed and recorded.
const UNDER_WAY_MAX: f64 = 0.99;

impl ProgressView {
    /// The mods that are done.
    pub fn mods_done(&self) -> usize {
        self.finished.len()
    }

    fn ended(&self, id: u64) -> bool {
        self.finished.contains(&id) || self.failed.contains(&id)
    }

    /// The part of an item under way (all bytes there still waits for the install).
    fn under_way(progress: &SteamProgress) -> f64 {
        progress.fraction().unwrap_or(0.0).min(UNDER_WAY_MAX)
    }

    /// The mods under way with their done part (a mod without a known size yet counts as 0).
    pub fn active_items(&self) -> impl Iterator<Item = (u64, f32)> + '_ {
        self.items.iter().filter(|(id, _)| !self.ended(**id)).map(|(&id, p)| (id, Self::under_way(p) as f32))
    }

    /// The done part of the whole operation. A mod update counts every mod alike (an ended one as whole, one under
    /// way by its part, one not started yet as 0): the bar cannot reach 100 % while mods still wait or install,
    /// and it does not jump back when the size of a later mod becomes known. A server update counts its bytes.
    pub fn fraction(&self) -> f32 {
        if self.mods_total == 0 {
            return self.global.fraction().unwrap_or(0.0) as f32;
        }
        let under_way: f64 =
            self.items.iter().filter(|(id, _)| !self.ended(**id)).map(|(_, p)| Self::under_way(p)).sum();
        let ended = self.finished.union(&self.failed).count() as f64;
        ((ended + under_way) / self.mods_total as f64).clamp(0.0, 1.0) as f32
    }

    /// Records one report. A whole of 0/0 is a value like any other (the last sized mod may have failed); only
    /// [`ProgressHub::begin_operation`] clears the view.
    fn record(&mut self, progress: SteamProgress) {
        if progress.is_file() {
            self.items.insert(progress.published_id, progress);
        } else {
            self.global = progress;
        }
    }

    /// `bytes` came over the network: the speed over the last second, smoothed so it does not jump with every chunk.
    fn downloaded(&mut self, bytes: u64, speed: &mut SpeedState, now: Instant) {
        // The window starts with the first chunk, before it is counted.
        let from = *speed.from.get_or_insert((now, speed.network));
        speed.network += bytes;
        speed.advanced_at = Some(now);
        if now.duration_since(from.0) >= SPEED_WINDOW {
            let rate = (speed.network - from.1) as f64 / now.duration_since(from.0).as_secs_f64();
            self.bytes_per_second = Some(self.bytes_per_second.map_or(rate, |old| old * 0.5 + rate * 0.5));
            speed.from = Some((now, speed.network));
        }
    }

    /// The view as shown at `now`: a speed with no new bytes for a while is 0.
    fn at(&self, speed: &SpeedState, now: Instant) -> Self {
        let mut view = self.clone();
        let stale = speed.advanced_at.is_some_and(|at| now.duration_since(at) >= SPEED_STALE);
        if stale && view.bytes_per_second.is_some() {
            view.bytes_per_second = Some(0.0);
        }
        view
    }
}

/// Where download progress goes (`TrebuchetLib/Services/Progress.cs` and `Steam.SetTemporaryProgress`).
///
/// The GUI sets the main sink once (Steam widget, mod list rows); a dialog can take the progress for a while
/// with [`ProgressHub::set_temporary`] (onboarding dialogs in the C# version).
#[derive(Default)]
pub struct ProgressHub {
    state: Mutex<HubState>,
}

impl std::fmt::Debug for ProgressHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgressHub").field("last", &self.last()).finish_non_exhaustive()
    }
}

impl ProgressHub {
    /// Without a sink: reports are only kept as the last value.
    pub fn new() -> Self {
        Self::default()
    }

    /// The sink that gets the progress unless a temporary one is set.
    pub fn set_sink(&self, sink: Option<SteamProgressSink>) {
        self.lock().main = sink;
    }

    /// Sends the progress to `sink` until [`ProgressHub::restore`] or until the guard is dropped
    /// (`Steam.SetTemporaryProgress`, `Operations.SetDownloaderProgress`).
    pub fn set_temporary(&self, sink: SteamProgressSink) -> TemporaryProgress<'_> {
        self.lock().temporary = Some(sink);
        TemporaryProgress { hub: self }
    }

    /// Back to the main sink (`Steam.RestoreProgress`).
    pub fn restore(&self) {
        self.lock().temporary = None;
    }

    /// Reports one value. The sink is called outside the lock, so it may report again.
    pub fn report(&self, progress: SteamProgress) {
        if let Some(sink) = self.record(progress) {
            sink(progress);
        }
    }

    /// Records one value (last value and view) and returns the sink to call with it, outside every lock.
    fn record(&self, progress: SteamProgress) -> Option<SteamProgressSink> {
        let mut state = self.lock();
        state.last = progress;
        state.view.record(progress);
        state.temporary.clone().or_else(|| state.main.clone())
    }

    /// `bytes` came over the network (one chunk from the CDN) in `operation`: counted for the speed, unless a newer
    /// operation began meanwhile.
    pub fn add_downloaded(&self, operation: u64, bytes: u64) {
        let mut state = self.lock();
        if state.operation != operation {
            return;
        }
        let HubState { view, speed, .. } = &mut *state;
        view.downloaded(bytes, speed, Instant::now());
    }

    /// A new download starts: the view of the one before goes (mods, outcomes, speed). Returns its number.
    pub fn begin_operation(&self) -> u64 {
        let mut state = self.lock();
        state.view = ProgressView::default();
        state.speed = SpeedState::default();
        state.operation += 1;
        state.operation
    }

    /// The last reported value (`Progress.GetProgressAsync`).
    pub fn last(&self) -> SteamProgress {
        self.lock().last
    }

    /// What the running download did so far (every mod, the whole download, the speed).
    pub fn view(&self) -> ProgressView {
        let state = self.lock();
        state.view.at(&state.speed, Instant::now())
    }

    /// The outcome of a workshop item is final: installed and recorded (counted as done) or failed. Either way its
    /// row stops showing progress.
    pub fn end_item(&self, published_id: u64, installed: bool) {
        let mut state = self.lock();
        let set = if installed { &mut state.view.finished } else { &mut state.view.failed };
        set.insert(published_id);
    }

    /// How many mods the update that starts downloads (after [`ModProgress::new`], which clears the view).
    pub fn set_mods_total(&self, count: usize) {
        self.lock().view.mods_total = count;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Restores the main progress sink when dropped.
pub struct TemporaryProgress<'a> {
    hub: &'a ProgressHub,
}

impl Drop for TemporaryProgress<'_> {
    fn drop(&mut self) {
        self.hub.restore();
    }
}

/// Scale of [`ProgressEvent::Percent`] when it becomes a [`SteamProgress`] (current out of 10000).
const PERCENT_SCALE: u64 = 10_000;

fn percent_progress(pct: f32, published_id: u64) -> SteamProgress {
    let current = ((pct.clamp(0.0, 100.0) as f64) * (PERCENT_SCALE as f64 / 100.0)).round() as u64;
    SteamProgress { current, total: PERCENT_SCALE, published_id }
}

/// Turns the backend events of a server (app) download into global progress.
pub fn app_progress_sink(hub: Arc<ProgressHub>, operation: u64) -> ProgressSink {
    let total = Arc::new(Mutex::new(0u64));
    Arc::new(move |event| {
        let progress = match event {
            ProgressEvent::Started { total_bytes, .. } => {
                *total.lock().unwrap_or_else(PoisonError::into_inner) = total_bytes;
                SteamProgress { current: 0, total: total_bytes, published_id: 0 }
            }
            ProgressEvent::Bytes { done, total } => SteamProgress { current: done, total, published_id: 0 },
            ProgressEvent::Percent(pct) => percent_progress(pct, 0),
            ProgressEvent::Finished { .. } => {
                let total = *total.lock().unwrap_or_else(PoisonError::into_inner);
                SteamProgress { current: total, total, published_id: 0 }
            }
            ProgressEvent::Downloaded { bytes } => {
                hub.add_downloaded(operation, bytes);
                return;
            }
            ProgressEvent::Message(_) | ProgressEvent::Ended { .. } => return,
        };
        hub.report(progress);
    })
}

#[derive(Debug, Default)]
struct ModTotals {
    /// Bytes of the items that finished.
    finished: u64,
    /// Sum of the totals of every item that started so far.
    known_total: u64,
    /// The items under way (several download at the same time): total and done bytes.
    active: std::collections::HashMap<u64, (u64, u64)>,
}

impl ModTotals {
    /// Progress of the whole update: finished items and what the active ones did.
    fn global(&self) -> SteamProgress {
        let done: u64 = self.active.values().map(|&(_, done)| done).sum();
        SteamProgress { current: self.finished + done, total: self.known_total, published_id: 0 }
    }
}

/// Turns the backend events of a mod update into progress per mod (`published_id` set) and for the whole update
/// (like `ContentDownloader` reports both), so mod list rows and the Steam widget can show them.
#[derive(Clone)]
pub struct ModProgress {
    hub: Arc<ProgressHub>,
    totals: Arc<Mutex<ModTotals>>,
    operation: u64,
}

impl ModProgress {
    /// Starts a mod update on `hub` (reports `Progress.Empty` like `DownloadSteam3Async`).
    pub fn new(hub: Arc<ProgressHub>) -> Self {
        let operation = hub.begin_operation();
        hub.report(SteamProgress::EMPTY);
        Self { hub, totals: Arc::default(), operation }
    }

    /// Sink for the download of one item.
    pub fn item_sink(&self, published_id: u64) -> ProgressSink {
        let this = self.clone();
        Arc::new(move |event| this.on_event(published_id, event))
    }

    fn on_event(&self, published_id: u64, event: ProgressEvent) {
        // The totals and the view change in the same order for every mod (the view is recorded while the totals are
        // still locked), so a mod running side by side cannot publish an older whole after a newer one. The sinks
        // are called after both locks.
        let notify = {
            let mut t = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
            let (item, global) = match event {
                ProgressEvent::Started { total_bytes, .. } => {
                    // Started again (the fallback after a failure): what the first try counted goes.
                    if let Some((total, _)) = t.active.insert(published_id, (total_bytes, 0)) {
                        t.known_total -= total;
                    }
                    t.known_total += total_bytes;
                    (Some(SteamProgress { current: 0, total: total_bytes, published_id }), None)
                }
                ProgressEvent::Bytes { done, total } => {
                    let (known, _) = t.active.get(&published_id).copied().unwrap_or((0, 0));
                    if total != known {
                        t.known_total = t.known_total - known + total;
                    }
                    t.active.insert(published_id, (total, done.min(total)));
                    (Some(SteamProgress { current: done, total, published_id }), Some(t.global()))
                }
                ProgressEvent::Percent(pct) => (Some(percent_progress(pct, published_id)), None),
                ProgressEvent::Finished { .. } => {
                    let (total, _) = t.active.remove(&published_id).unwrap_or((0, 0));
                    t.finished += total;
                    (Some(SteamProgress { current: total, total, published_id }), Some(t.global()))
                }
                ProgressEvent::Ended { installed } => {
                    // A failed item no longer counts in the bytes of the whole update: the new whole goes out at once.
                    let global = (!installed).then(|| t.active.remove(&published_id)).flatten().map(|(total, _)| {
                        t.known_total -= total;
                        t.global()
                    });
                    self.hub.end_item(published_id, installed);
                    (None, global)
                }
                ProgressEvent::Downloaded { bytes } => {
                    self.hub.add_downloaded(self.operation, bytes);
                    return;
                }
                ProgressEvent::Message(_) => return,
            };
            let mut notify = Vec::with_capacity(2);
            for progress in item.into_iter().chain(global) {
                if let Some(sink) = self.hub.record(progress) {
                    notify.push((sink, progress));
                }
            }
            notify
        };
        for (sink, progress) in notify {
            sink(progress);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_keeps_every_mod_of_a_side_by_side_update() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        hub.set_mods_total(3);
        let (one, two) = (mods.item_sink(1), mods.item_sink(2));
        one(ProgressEvent::Started { label: String::new(), total_bytes: 100 });
        two(ProgressEvent::Started { label: String::new(), total_bytes: 300 });
        one(ProgressEvent::Bytes { done: 50, total: 100 });
        two(ProgressEvent::Bytes { done: 30, total: 300 });
        let view = hub.view();
        // Both rows have their own part, although the last report was the whole update.
        let mut active: Vec<(u64, f32)> = view.active_items().collect();
        active.sort_by_key(|(id, _)| *id);
        assert_eq!(active, vec![(1, 0.5), (2, 0.1)]);
        assert_eq!(view.global, SteamProgress { current: 80, total: 400, published_id: 0 });
        assert_eq!((view.mods_done(), view.mods_total), (0, 3));
        one(ProgressEvent::Finished { label: String::new() });
        one(ProgressEvent::Ended { installed: true });
        let view = hub.view();
        assert_eq!(view.mods_done(), 1);
        assert_eq!(view.active_items().map(|(id, _)| id).collect::<Vec<_>>(), vec![2]);
        // The next operation starts empty.
        let _next = ModProgress::new(hub.clone());
        assert_eq!(hub.view(), ProgressView::default());
    }

    #[test]
    fn the_bar_counts_every_mod_and_done_means_finished() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        hub.set_mods_total(4);
        let (small, big, empty) = (mods.item_sink(1), mods.item_sink(2), mods.item_sink(3));
        small(ProgressEvent::Started { label: String::new(), total_bytes: 10 });
        small(ProgressEvent::Bytes { done: 10, total: 10 });
        small(ProgressEvent::Finished { label: String::new() });
        // All bytes are there and the backend is done, but the install is not recorded yet: under way, not done.
        assert_eq!(hub.view().mods_done(), 0);
        assert_eq!(hub.view().active_items().count(), 1);
        small(ProgressEvent::Ended { installed: true });
        // One of four mods: a quarter, although the only known bytes are all done.
        assert_eq!(hub.view().fraction(), 0.25);
        big(ProgressEvent::Started { label: String::new(), total_bytes: 1000 });
        big(ProgressEvent::Bytes { done: 500, total: 1000 });
        assert_eq!(hub.view().fraction(), 1.5 / 4.0);
        // A mod without bytes counts once it is installed.
        empty(ProgressEvent::Started { label: String::new(), total_bytes: 0 });
        empty(ProgressEvent::Ended { installed: true });
        assert_eq!(hub.view().mods_done(), 2);
        assert_eq!(hub.view().fraction(), 2.5 / 4.0);
        // A failed mod is no longer under way and not done; the bar counts it as settled.
        big(ProgressEvent::Ended { installed: false });
        let view = hub.view();
        assert_eq!(view.active_items().count(), 0);
        assert_eq!(view.mods_done(), 2);
        assert_eq!(view.fraction(), 0.75);
    }

    #[test]
    fn a_failed_mod_leaves_the_whole_at_once() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        hub.set_mods_total(2);
        let (failing, going) = (mods.item_sink(1), mods.item_sink(2));
        failing(ProgressEvent::Started { label: String::new(), total_bytes: 1000 });
        going(ProgressEvent::Started { label: String::new(), total_bytes: 1000 });
        failing(ProgressEvent::Bytes { done: 800, total: 1000 });
        going(ProgressEvent::Bytes { done: 100, total: 1000 });
        assert_eq!(hub.view().global, SteamProgress { current: 900, total: 2000, published_id: 0 });
        failing(ProgressEvent::Ended { installed: false });
        // Published right away, without waiting for the other mod.
        assert_eq!(hub.view().global, SteamProgress { current: 100, total: 1000, published_id: 0 });
    }

    #[test]
    fn bytes_of_an_ended_operation_do_not_count_in_the_next() {
        let hub = ProgressHub::new();
        let old = hub.begin_operation();
        let new = hub.begin_operation();
        // A chunk task of the old operation reports late: dropped. The window of the new one starts with its own.
        hub.add_downloaded(old, 1_000_000);
        assert_eq!(hub.lock().speed.network, 0);
        hub.add_downloaded(new, 10);
        assert_eq!(hub.lock().speed.network, 10);
    }

    #[test]
    fn only_bytes_from_the_network_make_the_speed() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        let one = mods.item_sink(1);
        one(ProgressEvent::Started { label: String::new(), total_bytes: 1_000_000 });
        // Chunks copied from the old file move the bar, not the speed.
        one(ProgressEvent::Bytes { done: 900_000, total: 1_000_000 });
        assert_eq!(hub.view().bytes_per_second, None);
        let mut view = ProgressView::default();
        let mut speed = SpeedState::default();
        let start = Instant::now();
        view.downloaded(100, &mut speed, start);
        view.downloaded(100, &mut speed, start + Duration::from_secs(1));
        assert_eq!(view.bytes_per_second, Some(200.0));
    }

    #[test]
    fn a_whole_of_nothing_does_not_clear_the_view() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        hub.set_mods_total(2);
        let (failing, preparing) = (mods.item_sink(1), mods.item_sink(2));
        failing(ProgressEvent::Started { label: String::new(), total_bytes: 500 });
        failing(ProgressEvent::Bytes { done: 100, total: 500 });
        // The second mod still fetches its manifest: no size yet.
        preparing(ProgressEvent::Started { label: String::new(), total_bytes: 0 });
        failing(ProgressEvent::Ended { installed: false });
        // The whole is now 0/0, which must not look like the start of a new operation.
        let view = hub.view();
        assert_eq!(view.global, SteamProgress { current: 0, total: 0, published_id: 0 });
        assert_eq!(view.mods_total, 2);
        assert!(view.failed.contains(&1));
        assert_eq!(view.active_items().map(|(id, _)| id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(view.fraction(), 0.5);
    }

    #[test]
    fn a_single_mod_reaches_100_percent_only_when_installed() {
        let hub = Arc::new(ProgressHub::new());
        let mods = ModProgress::new(hub.clone());
        hub.set_mods_total(1);
        let one = mods.item_sink(1);
        one(ProgressEvent::Started { label: String::new(), total_bytes: 100 });
        one(ProgressEvent::Bytes { done: 100, total: 100 });
        one(ProgressEvent::Finished { label: String::new() });
        assert!(hub.view().fraction() < 1.0);
        assert!(hub.view().active_items().all(|(_, part)| part < 1.0));
        one(ProgressEvent::Ended { installed: true });
        assert_eq!(hub.view().fraction(), 1.0);
    }

    #[test]
    fn a_stalled_download_shows_no_speed() {
        let mut view = ProgressView::default();
        let mut speed = SpeedState::default();
        let start = Instant::now();
        view.downloaded(1_000_000, &mut speed, start);
        view.downloaded(1_000_000, &mut speed, start + Duration::from_secs(1));
        assert_eq!(view.at(&speed, start + Duration::from_secs(2)).bytes_per_second, Some(2_000_000.0));
        assert_eq!(view.at(&speed, start + Duration::from_secs(5)).bytes_per_second, Some(0.0));
    }

    #[test]
    fn the_speed_is_measured_over_a_second() {
        let mut view = ProgressView::default();
        let mut speed = SpeedState::default();
        let start = Instant::now();
        view.downloaded(1_000_000, &mut speed, start);
        view.downloaded(1_000_000, &mut speed, start + Duration::from_millis(500));
        assert_eq!(view.bytes_per_second, None);
        view.downloaded(1_000_000, &mut speed, start + Duration::from_secs(1));
        assert_eq!(view.bytes_per_second, Some(3_000_000.0));
    }

    #[test]
    fn one_operation_at_a_time() {
        let gate = OperationGate::new();
        let mut rx = gate.subscribe();
        assert_eq!(gate.status(), SteamStatus::StandBy);
        assert_eq!(gate.enter(SteamStatus::StandBy).unwrap_err(), StatusError::NotAnOperation);
        {
            let guard = gate.enter(SteamStatus::UpdatingMods).unwrap();
            assert_eq!(gate.status(), SteamStatus::UpdatingMods);
            assert!(rx.has_changed().unwrap());
            assert_eq!(*rx.borrow_and_update(), SteamStatus::UpdatingMods);
            let second = gate.enter(SteamStatus::UpdatingServers).unwrap_err();
            assert_eq!(second.to_string(), "Operation is already on going");
            assert!(!guard.token().is_cancelled());
            gate.cancel_operation();
            assert!(guard.token().is_cancelled());
        }
        assert_eq!(gate.status(), SteamStatus::StandBy);
        assert_eq!(*rx.borrow_and_update(), SteamStatus::StandBy);
        // Cancel while idle does nothing, and the next operation gets a fresh token.
        gate.cancel_operation();
        let guard = gate.enter(SteamStatus::UpdatingServers).unwrap();
        assert!(!guard.token().is_cancelled());
    }

    #[test]
    fn temporary_progress_is_restored() {
        let hub = ProgressHub::new();
        let main = Arc::new(Mutex::new(Vec::new()));
        let temp = Arc::new(Mutex::new(Vec::new()));
        let (m, t) = (main.clone(), temp.clone());
        hub.set_sink(Some(Arc::new(move |p| m.lock().unwrap().push(p))));
        hub.report(SteamProgress { current: 1, total: 2, published_id: 0 });
        {
            let _guard = hub.set_temporary(Arc::new(move |p| t.lock().unwrap().push(p)));
            hub.report(SteamProgress { current: 2, total: 2, published_id: 0 });
        }
        hub.report(SteamProgress::EMPTY);
        assert_eq!(main.lock().unwrap().len(), 2);
        assert_eq!(temp.lock().unwrap().len(), 1);
        assert_eq!(hub.last(), SteamProgress::EMPTY);
        assert!(!hub.last().is_file());
        assert_eq!(SteamProgress { current: 1, total: 4, published_id: 9 }.fraction(), Some(0.25));
    }

    #[test]
    fn mod_progress_per_item_and_global() {
        let hub = Arc::new(ProgressHub::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        hub.set_sink(Some(Arc::new(move |p| s.lock().unwrap().push(p))));
        let progress = ModProgress::new(hub.clone());
        let a = progress.item_sink(11);
        a(ProgressEvent::Started { label: "A".into(), total_bytes: 100 });
        a(ProgressEvent::Bytes { done: 50, total: 100 });
        a(ProgressEvent::Finished { label: "A".into() });
        let b = progress.item_sink(22);
        b(ProgressEvent::Started { label: "B".into(), total_bytes: 300 });
        b(ProgressEvent::Bytes { done: 30, total: 300 });
        b(ProgressEvent::Message("ignored".into()));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0], SteamProgress::EMPTY);
        assert!(seen.contains(&SteamProgress { current: 50, total: 100, published_id: 11 }));
        assert!(seen.contains(&SteamProgress { current: 50, total: 100, published_id: 0 }));
        assert!(seen.contains(&SteamProgress { current: 100, total: 100, published_id: 0 }));
        assert_eq!(*seen.last().unwrap(), SteamProgress { current: 130, total: 400, published_id: 0 });
        drop(seen);

        // Several mods at the same time: the whole update counts what each of them did.
        let progress = ModProgress::new(hub.clone());
        let (c, d) = (progress.item_sink(33), progress.item_sink(44));
        c(ProgressEvent::Started { label: "C".into(), total_bytes: 100 });
        d(ProgressEvent::Started { label: "D".into(), total_bytes: 200 });
        c(ProgressEvent::Bytes { done: 40, total: 100 });
        d(ProgressEvent::Bytes { done: 50, total: 200 });
        assert_eq!(hub.last(), SteamProgress { current: 90, total: 300, published_id: 0 });
        c(ProgressEvent::Finished { label: "C".into() });
        assert_eq!(hub.last(), SteamProgress { current: 150, total: 300, published_id: 0 });
        d(ProgressEvent::Started { label: "D".into(), total_bytes: 250 });
        d(ProgressEvent::Bytes { done: 250, total: 250 });
        d(ProgressEvent::Finished { label: "D".into() });
        assert_eq!(hub.last(), SteamProgress { current: 350, total: 350, published_id: 0 });

        let app = app_progress_sink(hub.clone(), hub.begin_operation());
        app(ProgressEvent::Started { label: "app".into(), total_bytes: 10 });
        app(ProgressEvent::Percent(50.0));
        assert_eq!(hub.last(), SteamProgress { current: 5000, total: 10_000, published_id: 0 });
        app(ProgressEvent::Finished { label: "app".into() });
        assert_eq!(hub.last(), SteamProgress { current: 10, total: 10, published_id: 0 });
    }
}
