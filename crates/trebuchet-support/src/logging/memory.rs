//! The in-memory log of the console panel and the crash reports (port of `Trebuchet/InternalLogSink.cs` and the
//! batching options it is registered with in `App.ConfigureServices`).
//!
//! Events arrive in batches: at most 20 events, or what came within 500 ms (Serilog `BatchingOptions` with
//! `BatchSizeLimit = 20`, `BufferingTimeLimit = 500 ms`, `EagerlyEmitFirstEvent = false`). Each batch goes to every
//! subscriber (the console panels; server console lines included), and the events without a console source go into a
//! ring of the last 100 events, which the crash reports take.

use super::event::LogEvent;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// Events kept for the crash reports (`CircularBuffer<LogEvent>(100)`).
pub const MEMORY_LOG_CAPACITY: usize = 100;
/// Events per batch (`BatchSizeLimit`).
pub const BATCH_SIZE_LIMIT: usize = 20;
/// Longest wait before a batch goes out (`BufferingTimeLimit`).
pub const BATCH_TIME_LIMIT: Duration = Duration::from_millis(500);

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

enum Message {
    Event(Arc<LogEvent>),
    Flush(Sender<()>),
}

struct Shared {
    ring: Mutex<VecDeque<Arc<LogEvent>>>,
    subscribers: Mutex<Vec<(u64, Subscriber)>>,
    next_id: AtomicU64,
    disposed: AtomicBool,
    sender: Sender<Message>,
    capacity: usize,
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
    pub fn with_options(options: BatchOptions) -> Self {
        let (sender, receiver) = mpsc::channel();
        let shared = Arc::new(Shared {
            ring: Mutex::new(VecDeque::with_capacity(options.capacity)),
            subscribers: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            disposed: AtomicBool::new(false),
            sender,
            capacity: options.capacity,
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
        if !self.shared.disposed.load(Ordering::SeqCst) {
            let _ = self.shared.sender.send(Message::Event(event));
        }
    }

    /// The kept events, oldest first (`GetLastLogs`).
    pub fn last_logs(&self) -> Vec<Arc<LogEvent>> {
        lock(&self.shared.ring).iter().cloned().collect()
    }

    /// Sends out the queued events now and waits until that is done, at most `timeout`. Returns false when the
    /// batch did not go out in time (e.g. a subscriber blocks).
    pub fn flush(&self, timeout: Duration) -> bool {
        let (ack, done) = mpsc::channel();
        if self.shared.sender.send(Message::Flush(ack)).is_err() {
            return false;
        }
        done.recv_timeout(timeout).is_ok()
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
        lock(&self.shared.ring).clear();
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

impl LogSubscription {
    /// Ends the subscription (same as dropping it).
    pub fn unsubscribe(self) {}
}

impl Drop for LogSubscription {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            lock(&shared.subscribers).retain(|(id, _)| *id != self.id);
        }
    }
}

fn run_batches(receiver: Receiver<Message>, shared: Weak<Shared>, options: BatchOptions) {
    loop {
        let deadline = Instant::now() + options.time_limit;
        let mut batch = Vec::new();
        let mut acks = Vec::new();
        let mut closed = false;
        while batch.len() < options.size_limit.max(1) {
            let wait = deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(wait) {
                Ok(Message::Event(event)) => batch.push(event),
                Ok(Message::Flush(ack)) => {
                    acks.push(ack);
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    closed = true;
                    break;
                }
            }
        }
        if !batch.is_empty() {
            match shared.upgrade() {
                Some(shared) => emit_batch(&shared, &batch),
                None => return,
            }
        }
        for ack in acks {
            let _ = ack.send(());
        }
        if closed {
            return;
        }
    }
}

/// `EmitBatchAsync`: ring without the console lines, then every subscriber with the whole batch.
fn emit_batch(shared: &Shared, batch: &[Arc<LogEvent>]) {
    if shared.disposed.load(Ordering::SeqCst) {
        return;
    }
    {
        let mut ring = lock(&shared.ring);
        for event in batch.iter().filter(|event| event.console_source().is_none()) {
            if ring.len() == shared.capacity {
                ring.pop_front();
            }
            if shared.capacity > 0 {
                ring.push_back(event.clone());
            }
        }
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
