//! One Steam operation at a time, its cancellation, and the progress shown in the GUI.
//!
//! Port of `TrebuchetLib/SteamStatus.cs`, `Steam.EnterStatus`/`CancelOperation`/`StatusChanged`,
//! `DepotDownloader/Progress.cs` and `TrebuchetLib/Services/Progress.cs` (with `SetTemporaryProgress`/`RestoreProgress`).

use crate::backend::{ProgressEvent, ProgressSink};
use std::collections::HashMap;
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
    /// Start of the window the speed is measured over: when, and the done bytes then.
    speed_from: Option<(Instant, u64)>,
}

/// How long the speed is measured before it is shown again.
const SPEED_WINDOW: Duration = Duration::from_secs(1);

/// Everything the GUI shows of the running download (the Steam card and the rows of the mod lists, like the old
/// Trebuchet did): the whole download, each mod, how many mods and the speed. Cleared when an operation starts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProgressView {
    /// The whole download (`published_id` 0).
    pub global: SteamProgress,
    /// Each workshop item of a mod update that reported progress, by id.
    pub items: HashMap<u64, SteamProgress>,
    /// How many mods the update downloads (0 for a server update).
    pub mods_total: usize,
    /// Bytes per second over the last second, `None` until measured.
    pub bytes_per_second: Option<f64>,
}

impl ProgressView {
    /// The mods that are done.
    pub fn mods_done(&self) -> usize {
        self.items.values().filter(|p| p.total > 0 && p.current >= p.total).count()
    }

    /// The mods under way with their done part (a mod without a known size yet counts as 0).
    pub fn active_items(&self) -> impl Iterator<Item = (u64, f32)> + '_ {
        self.items
            .iter()
            .filter(|(_, p)| p.total == 0 || p.current < p.total)
            .map(|(&id, p)| (id, p.fraction().unwrap_or(0.0) as f32))
    }

    fn record(&mut self, progress: SteamProgress, speed_from: &mut Option<(Instant, u64)>, now: Instant) {
        if progress == SteamProgress::EMPTY {
            *self = Self::default();
            *speed_from = None;
            return;
        }
        if progress.is_file() {
            self.items.insert(progress.published_id, progress);
            return;
        }
        self.global = progress;
        match *speed_from {
            Some((from, bytes)) if now.duration_since(from) >= SPEED_WINDOW => {
                let seconds = now.duration_since(from).as_secs_f64();
                let rate = progress.current.saturating_sub(bytes) as f64 / seconds;
                // Smoothed, so the number does not jump with every chunk.
                self.bytes_per_second = Some(self.bytes_per_second.map_or(rate, |old| old * 0.5 + rate * 0.5));
                *speed_from = Some((now, progress.current));
            }
            Some(_) => {}
            None => *speed_from = Some((now, progress.current)),
        }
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
        let sink = {
            let mut state = self.lock();
            state.last = progress;
            let HubState { view, speed_from, .. } = &mut *state;
            view.record(progress, speed_from, Instant::now());
            state.temporary.clone().or_else(|| state.main.clone())
        };
        if let Some(sink) = sink {
            sink(progress);
        }
    }

    /// The last reported value (`Progress.GetProgressAsync`).
    pub fn last(&self) -> SteamProgress {
        self.lock().last
    }

    /// What the running download did so far (every mod, the whole download, the speed).
    pub fn view(&self) -> ProgressView {
        self.lock().view.clone()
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
pub fn app_progress_sink(hub: Arc<ProgressHub>) -> ProgressSink {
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
            ProgressEvent::Message(_) => return,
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
}

impl ModProgress {
    /// Starts a mod update on `hub` (reports `Progress.Empty` like `DownloadSteam3Async`).
    pub fn new(hub: Arc<ProgressHub>) -> Self {
        hub.report(SteamProgress::EMPTY);
        Self { hub, totals: Arc::default() }
    }

    /// Sink for the download of one item.
    pub fn item_sink(&self, published_id: u64) -> ProgressSink {
        let this = self.clone();
        Arc::new(move |event| this.on_event(published_id, event))
    }

    fn on_event(&self, published_id: u64, event: ProgressEvent) {
        let (item, global) = {
            let mut t = self.totals.lock().unwrap_or_else(PoisonError::into_inner);
            match event {
                ProgressEvent::Started { total_bytes, .. } => {
                    // Started again (the fallback after a failure): what the first try counted goes.
                    if let Some((total, _)) = t.active.insert(published_id, (total_bytes, 0)) {
                        t.known_total -= total;
                    }
                    t.known_total += total_bytes;
                    (SteamProgress { current: 0, total: total_bytes, published_id }, None)
                }
                ProgressEvent::Bytes { done, total } => {
                    let (known, _) = t.active.get(&published_id).copied().unwrap_or((0, 0));
                    if total != known {
                        t.known_total = t.known_total - known + total;
                    }
                    t.active.insert(published_id, (total, done.min(total)));
                    (SteamProgress { current: done, total, published_id }, Some(t.global()))
                }
                ProgressEvent::Percent(pct) => (percent_progress(pct, published_id), None),
                ProgressEvent::Finished { .. } => {
                    let (total, _) = t.active.remove(&published_id).unwrap_or((0, 0));
                    t.finished += total;
                    (SteamProgress { current: total, total, published_id }, Some(t.global()))
                }
                ProgressEvent::Message(_) => return,
            }
        };
        self.hub.report(item);
        if let Some(global) = global {
            self.hub.report(global);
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
        let view = hub.view();
        assert_eq!(view.mods_done(), 1);
        assert_eq!(view.active_items().map(|(id, _)| id).collect::<Vec<_>>(), vec![2]);
        // The next operation starts empty.
        let _next = ModProgress::new(hub.clone());
        assert_eq!(hub.view(), ProgressView::default());
    }

    #[test]
    fn the_speed_is_measured_over_a_second() {
        let mut view = ProgressView::default();
        let mut from = None;
        let start = Instant::now();
        let at = |bytes| SteamProgress { current: bytes, total: 10_000_000, published_id: 0 };
        view.record(at(0), &mut from, start);
        view.record(at(1_000_000), &mut from, start + Duration::from_millis(500));
        assert_eq!(view.bytes_per_second, None);
        view.record(at(2_000_000), &mut from, start + Duration::from_secs(1));
        assert_eq!(view.bytes_per_second, Some(2_000_000.0));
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

        let app = app_progress_sink(hub.clone());
        app(ProgressEvent::Started { label: "app".into(), total_bytes: 10 });
        app(ProgressEvent::Percent(50.0));
        assert_eq!(hub.last(), SteamProgress { current: 5000, total: 10_000, published_id: 0 });
        app(ProgressEvent::Finished { label: "app".into() });
        assert_eq!(hub.last(), SteamProgress { current: 10, total: 10, published_id: 0 });
    }
}
