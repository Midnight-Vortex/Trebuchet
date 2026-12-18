//! The in-memory log of the console panel and the crash reports (port of `Trebuchet/InternalLogSink.cs` and the
//! batching options it is registered with in `App.ConfigureServices`).
//!
//! Events arrive in batches: at most 20 events, or what came within 500 ms (Serilog `BatchingOptions` with
//! `BatchSizeLimit = 20`, `BufferingTimeLimit = 500 ms`, `EagerlyEmitFirstEvent = false`). Each batch goes to every
//! subscriber (the console panels; server console lines included), and the events without a console source go into a
//! ring of the last 100 events, which the crash reports take.

use super::event::{LogEvent, LogLevel};
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// Events kept for the crash reports (`CircularBuffer<LogEvent>(100)`).
pub const MEMORY_LOG_CAPACITY: usize = 100;
/// Events per batch (`BatchSizeLimit`).
pub const BATCH_SIZE_LIMIT: usize = 20;
/// Longest wait before a batch goes out (`BufferingTimeLimit`).
pub const BATCH_TIME_LIMIT: Duration = Duration::from_millis(500);
const QUEUE_LIMIT: usize = 1024;

/// A batch of events as the subscribers receive it.
pub type LogBatch = [Arc<LogEvent>];

type Subscriber = Arc<dyn Fn(&LogBatch) + Send + Sync>;

/// Size and time limit of the batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchOptions {
    /// Events per batch.
    pub size_limit: usize,
    /// Longest wait before a batch goes out.
    pub time_limit: Duration,
    /// Events kept in the ring.
    pub capacity: usize,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self { size_limit: BATCH_SIZE_LIMIT, time_limit: BATCH_TIME_LIMIT, capacity: MEMORY_LOG_CAPACITY }
    }
}

#[derive(Default)]
struct Backlog {
    events: VecDeque<Arc<LogEvent>>,
    ring: VecDeque<Arc<LogEvent>>,
    dropped: u64,
    flush_requested: u64,
    flushed: u64,
}

struct Shared {
    backlog: Mutex<Backlog>,
    progress: Condvar,
    subscribers: Mutex<Vec<(u64, Subscriber)>>,
    next_id: AtomicU64,
    disposed: AtomicBool,
    wake: SyncSender<()>,
    options: BatchOptions,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicking subscriber must not stop the log: the data stays usable.
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The in-memory log (C# `InternalLogSink`). Cheap to clone; all clones share the ring and the subscribers.
#[derive(Clone)]
pub struct InMemoryLog {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for InMemoryLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryLog").finish_non_exhaustive()
    }
}

impl InMemoryLog {
    /// A log with the batching of Trebuchet (20 events or 500 ms, 100 events kept).
    pub fn new() -> Self {
        Self::with_options(BatchOptions::default())
    }

    /// A log with other batch limits (tests).
    pub fn with_options(mut options: BatchOptions) -> Self {
        options.size_limit = options.size_limit.clamp(1, QUEUE_LIMIT);
        // One wake-up covers all pending batches and flush requests.
        let (wake, receiver) = mpsc::sync_channel(1);
        let shared = Arc::new(Shared {
            backlog: Mutex::new(Backlog::default()),
            progress: Condvar::new(),
            subscribers: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            disposed: AtomicBool::new(false),
            wake,
            options,
        });
        let weak = Arc::downgrade(&shared);
        let spawned = thread::Builder::new()
            .name("trebuchet-log-batches".to_owned())
            .spawn(move || run_batches(receiver, weak, options));
        if spawned.is_err() {
            // No thread: the events are dropped, like a sink that failed to start.
            shared.disposed.store(true, Ordering::SeqCst);
        }
        Self { shared }
    }

    /// Queues an event for the next batch.
    pub fn push(&self, event: Arc<LogEvent>) {
        let shared = &self.shared;
        let mut backlog = lock(&shared.backlog);
        if backlog.events.len() >= QUEUE_LIMIT {
            if event.level < LogLevel::Error {
                backlog.dropped = backlog.dropped.saturating_add(1);
                return;
            }
            // An error makes room: a lesser line goes first, else the oldest error. Logging never waits (it may run
            // on the window thread or on the batch thread itself).
            let index = backlog.events.iter().position(|e| e.level < LogLevel::Error).unwrap_or(0);
            backlog.events.remove(index);
            backlog.dropped = backlog.dropped.saturating_add(1);
        }
        if self.is_disposed() {
            return;
        }
        backlog.events.push_back(event);
        if backlog.events.len() == shared.options.size_limit {
            let _ = shared.wake.try_send(());
        }
    }

    /// The kept events, oldest first (`GetLastLogs`).
    pub fn last_logs(&self) -> Vec<Arc<LogEvent>> {
        lock(&self.shared.backlog).ring.iter().cloned().collect()
    }

    /// Include pending events if a subscriber holds up delivery past the crash deadline.
    pub(crate) fn crash_logs(&self, timeout: Duration) -> Vec<Arc<LogEvent>> {
        if self.flush(timeout) {
            return self.last_logs();
        }
        let backlog = lock(&self.shared.backlog);
        let mut logs = backlog
            .ring
            .iter()
            .chain(&backlog.events)
            .rev()
            .filter(|e| e.console_source().is_none())
            .take(self.shared.options.capacity)
            .cloned()
            .collect::<Vec<_>>();
        logs.reverse();
        logs
    }

    /// Sends out the queued events now and waits until that is done, at most `timeout`. Returns false when the
    /// batch did not go out in time (e.g. a subscriber blocks).
    pub fn flush(&self, timeout: Duration) -> bool {
        let mut backlog = lock(&self.shared.backlog);
        if self.is_disposed() {
            return false;
        }
        backlog.flush_requested += 1;
        let request = backlog.flush_requested;
        let _ = self.shared.wake.try_send(());
        let (backlog, _) = self
            .shared
            .progress
            .wait_timeout_while(backlog, timeout, |b| b.flushed < request && !self.is_disposed())
            .unwrap_or_else(|e| e.into_inner());
        backlog.flushed >= request
    }

    /// Calls `callback` with every batch, on the batch thread. The callback must not block (post to the UI thread
    /// instead, as the C# console panel does). Dropping the returned subscription stops the calls.
    pub fn subscribe(&self, callback: impl Fn(&LogBatch) + Send + Sync + 'static) -> LogSubscription {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        lock(&self.shared.subscribers).push((id, Arc::new(callback)));
        LogSubscription { shared: Arc::downgrade(&self.shared), id }
    }

    /// Stops the log at shutdown (`Dispose`): no more events, no subscribers, the ring is emptied.
    pub fn dispose(&self) {
        self.shared.disposed.store(true, Ordering::SeqCst);
        lock(&self.shared.subscribers).clear();
        let mut backlog = lock(&self.shared.backlog);
        backlog.ring.clear();
        backlog.events.clear();
        self.shared.progress.notify_all();
        let _ = self.shared.wake.try_send(());
    }

    /// True after [`InMemoryLog::dispose`].
    pub fn is_disposed(&self) -> bool {
        self.shared.disposed.load(Ordering::SeqCst)
    }
}

impl Default for InMemoryLog {
    fn default() -> Self {
        Self::new()
    }
}

/// A subscription of [`InMemoryLog::subscribe`]; dropping it unsubscribes.
pub struct LogSubscription {
    shared: Weak<Shared>,
    id: u64,
}

impl LogSubscription {}

impl Drop for LogSubscription {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            lock(&shared.subscribers).retain(|(id, _)| *id != self.id);
        }
    }
}

fn run_batches(receiver: Receiver<()>, shared: Weak<Shared>, options: BatchOptions) {
    let mut deadline = Instant::now() + options.time_limit;
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        if receiver.recv_timeout(wait) == Err(RecvTimeoutError::Disconnected) {
            return;
        }
        let Some(shared) = shared.upgrade() else { return };
        let mut backlog = lock(&shared.backlog);
        if shared.disposed.load(Ordering::SeqCst) {
            return;
        }
        let request = backlog.flush_requested;
        let flush = request != backlog.flushed;
        let elapsed = Instant::now() >= deadline;
        let dropped = std::mem::take(&mut backlog.dropped);
        if dropped != 0 {
            backlog.events.push_back(Arc::new(LogEvent::new(
                LogLevel::Warning,
                None,
                format!("{dropped} log lines dropped"),
            )));
        }
        let mut count = backlog.events.len();
        if !flush && !elapsed && dropped == 0 {
            count -= count % options.size_limit;
        }
        let events: Vec<_> = backlog.events.drain(..count).collect();
        for event in events.iter().filter(|e| e.console_source().is_none()) {
            if backlog.ring.len() == options.capacity {
                backlog.ring.pop_front();
            }
            if options.capacity > 0 {
                backlog.ring.push_back(event.clone());
            }
        }
        drop(backlog);
        shared.progress.notify_all();
        for batch in events.chunks(options.size_limit) {
            emit_batch(&shared, batch);
        }
        if flush {
            lock(&shared.backlog).flushed = request;
            shared.progress.notify_all();
        }
        if elapsed || flush || count != 0 {
            deadline = Instant::now() + options.time_limit;
        }
    }
}

/// Subscribers run directly on the batch thread, without another queue.
fn emit_batch(shared: &Shared, batch: &[Arc<LogEvent>]) {
    if shared.disposed.load(Ordering::SeqCst) {
        return;
    }
    let subscribers: Vec<Subscriber> = lock(&shared.subscribers).iter().map(|(_, s)| s.clone()).collect();
    for subscriber in subscribers {
        // A failing console panel must not end the logging thread.
        let _ = catch_unwind(AssertUnwindSafe(|| subscriber(batch)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::event::{FieldValue, LogLevel, TREB_SOURCE_FIELD};

    fn event(message: &str) -> Arc<LogEvent> {
        Arc::new(LogEvent::new(LogLevel::Information, Some("Test"), message))
    }

    #[test]
    fn overflow_counts_lost_lines_and_keeps_errors_even_when_delivery_stalls() {
        let log = InMemoryLog::with_options(BatchOptions { size_limit: 1, ..Default::default() });
        let (entered, waiting) = mpsc::sync_channel(1);
        let (resume, paused) = mpsc::sync_channel(1);
        let paused = Mutex::new(paused);
        let received = Arc::new(Mutex::new(Vec::new()));
        let seen = received.clone();
        let _subscription = log.subscribe(move |batch| {
            if batch[0].message == "pause" {
                entered.send(()).unwrap();
                let _ = lock(&paused).recv_timeout(Duration::from_secs(5));
            }
            lock(&seen).extend_from_slice(batch);
        });
        log.push(event("pause"));
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        let line = event("line");
        for _ in 0..QUEUE_LIMIT + 7 {
            log.push(line.clone());
        }
        let error = Arc::new(LogEvent::new(LogLevel::Error, None, "error"));
        let fatal = Arc::new(LogEvent::new(LogLevel::Fatal, None, "fatal"));
        log.push(error.clone());
        log.push(fatal.clone());
        assert_eq!(lock(&log.shared.backlog).events.len(), QUEUE_LIMIT);
        let crash = log.crash_logs(Duration::ZERO);
        assert_eq!(crash.len(), MEMORY_LOG_CAPACITY);
        assert!(crash.ends_with(&[error.clone(), fatal.clone()]));
        resume.send(()).unwrap();
        assert!(log.flush(Duration::from_secs(5)));
        let received = lock(&received);
        assert_eq!(received.len(), QUEUE_LIMIT + 2);
        assert!(received.contains(&error) && received.contains(&fatal));
        let warning = received.last().unwrap();
        assert_eq!(warning.level, LogLevel::Warning);
        assert_eq!(warning.message, "9 log lines dropped");
        assert_eq!(log.last_logs().last(), Some(warning));
    }

    #[test]
    fn an_error_only_burst_never_waits_and_keeps_the_newest_in_order() {
        let log = InMemoryLog::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let received = seen.clone();
        let _subscription = log.subscribe(move |batch| lock(&received).extend_from_slice(batch));
        let errors: Vec<_> =
            (0..QUEUE_LIMIT * 3).map(|i| Arc::new(LogEvent::new(LogLevel::Error, None, i.to_string()))).collect();
        for error in &errors {
            log.push(error.clone());
        }
        assert!(log.flush(Duration::from_secs(5)));
        let seen = lock(&seen);
        let numbers: Vec<usize> =
            seen.iter().filter(|e| e.level == LogLevel::Error).map(|e| e.message.parse().unwrap()).collect();
        assert!(numbers.windows(2).all(|w| w[0] < w[1]), "in order");
        assert_eq!(numbers.last(), Some(&(QUEUE_LIMIT * 3 - 1)), "the newest error is kept");
        let dropped: usize = seen
            .iter()
            .filter(|e| e.level == LogLevel::Warning)
            .map(|e| e.message.trim_end_matches(" log lines dropped").parse::<usize>().unwrap())
            .sum();
        assert_eq!(numbers.len() + dropped, QUEUE_LIMIT * 3, "every lost line is counted");
    }

    #[test]
    fn the_ring_keeps_the_last_hundred_events_without_console_lines() {
        let log = InMemoryLog::new();
        for i in 0..130 {
            log.push(event(&format!("event {i}")));
        }
        log.push(Arc::new(
            LogEvent::new(LogLevel::Information, None, "server line")
                .with_property(TREB_SOURCE_FIELD, FieldValue::Str("ServerLog".into())),
        ));
        assert!(log.flush(Duration::from_secs(5)));
        let logs = log.last_logs();
        assert_eq!(logs.len(), MEMORY_LOG_CAPACITY);
        assert_eq!(logs.first().unwrap().message, "event 30");
        assert_eq!(logs.last().unwrap().message, "event 129");
    }

    #[test]
    fn subscribers_get_batches_of_at_most_twenty_with_console_lines() {
        let log = InMemoryLog::with_options(BatchOptions { time_limit: Duration::from_secs(30), ..Default::default() });
        let sizes = Arc::new(Mutex::new(Vec::new()));
        let seen = sizes.clone();
        let subscription = log.subscribe(move |batch| seen.lock().unwrap().push(batch.len()));
        for i in 0..45 {
            log.push(event(&format!("{i}")));
        }
        log.push(Arc::new(
            LogEvent::new(LogLevel::Information, None, "rcon")
                .with_property(TREB_SOURCE_FIELD, FieldValue::Str("RCon".into())),
        ));
        assert!(log.flush(Duration::from_secs(5)));
        // 20 + 20 full batches; the flush sends the remaining 5 events and the RCon line.
        assert_eq!(*sizes.lock().unwrap(), [20, 20, 6]);
        drop(subscription);
        log.push(event("after"));
        assert!(log.flush(Duration::from_secs(5)));
        assert_eq!(sizes.lock().unwrap().len(), 3, "no calls after unsubscribing");
    }

    #[test]
    fn a_batch_goes_out_after_the_time_limit() {
        let log =
            InMemoryLog::with_options(BatchOptions { time_limit: Duration::from_millis(50), ..Default::default() });
        let (sender, receiver) = mpsc::channel();
        let _subscription = log.subscribe(move |batch| {
            let _ = sender.send(batch.len());
        });
        log.push(event("one"));
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)), Ok(1));
        assert_eq!(BATCH_TIME_LIMIT, Duration::from_millis(500));
        assert_eq!(BATCH_SIZE_LIMIT, 20);
    }

    #[test]
    fn a_failing_subscriber_does_not_stop_the_log() {
        let log = InMemoryLog::new();
        let _bad = log.subscribe(|_| panic!("console panel failed"));
        log.push(event("one"));
        assert!(log.flush(Duration::from_secs(5)));
        log.push(event("two"));
        assert!(log.flush(Duration::from_secs(5)));
        assert_eq!(log.last_logs().len(), 2);
    }

    #[test]
    fn dispose_empties_and_stops_the_log() {
        let log = InMemoryLog::new();
        log.push(event("one"));
        assert!(log.flush(Duration::from_secs(5)));
        log.dispose();
        assert!(log.is_disposed() && log.last_logs().is_empty());
        log.push(event("two"));
        log.flush(Duration::from_secs(5));
        assert!(log.last_logs().is_empty());
    }
}
