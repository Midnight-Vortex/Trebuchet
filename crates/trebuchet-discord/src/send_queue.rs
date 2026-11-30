//! A bounded queue that sends its items one by one with a pause between them, dropping the oldest when it is full (the
//! `Channel.CreateBounded(… DropOldest)` plus sender task shared by `BotAuditChannelFeed`, `BotCommunityLog` and
//! `BotModUpdateLog`). What can not be sent is dropped: these logs are a convenience and never hold anything up.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

struct Inner<T> {
    items: Mutex<VecDeque<T>>,
    limit: usize,
    notify: Notify,
    unsent: AtomicUsize,
    disposed: AtomicBool,
    started: AtomicBool,
    cancel: CancellationToken,
}

/// The queue (cheap to clone, all clones share it).
pub struct SendQueue<T> {
    inner: Arc<Inner<T>>,
}

impl<T> Clone for SendQueue<T> {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone() }
    }
}

impl<T: Send + 'static> SendQueue<T> {
    /// A queue that holds at most `limit` items.
    pub fn new(limit: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                items: Mutex::new(VecDeque::new()),
                limit,
                notify: Notify::new(),
                unsent: AtomicUsize::new(0),
                disposed: AtomicBool::new(false),
                started: AtomicBool::new(false),
                cancel: CancellationToken::new(),
            }),
        }
    }

    /// Starts the sender (once): `send` gets every item in order, `spacing` is waited after each.
    pub fn start<F, Fut>(&self, spacing: Duration, send: F)
    where
        F: Fn(T, CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let token = inner.cancel.clone();
            loop {
                let next = inner.items.lock().ok().and_then(|mut items| items.pop_front());
                match next {
                    Some(item) => {
                        tokio::select! {
                            () = send(item, token.clone()) => {}
                            () = token.cancelled() => {}
                        }
                        inner.unsent.fetch_sub(1, Ordering::SeqCst);
                        if token.is_cancelled() {
                            break;
                        }
                        if !spacing.is_zero() {
                            tokio::select! {
                                () = tokio::time::sleep(spacing) => {}
                                () = token.cancelled() => break,
                            }
                        }
                    }
                    None => {
                        tokio::select! {
                            () = inner.notify.notified() => {}
                            () = token.cancelled() => break,
                        }
                    }
                }
            }
        });
    }

    /// Queues an item; the oldest one is dropped when the queue is full. Nothing happens after [`dispose`](Self::dispose).
    pub fn push(&self, item: T) {
        if self.inner.disposed.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut items) = self.inner.items.lock() {
            if items.len() >= self.inner.limit && items.pop_front().is_some() {
                self.inner.unsent.fetch_sub(1, Ordering::SeqCst);
            }
            items.push_back(item);
            self.inner.unsent.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.notify.notify_one();
    }

    /// Items queued or being sent.
    pub fn unsent(&self) -> usize {
        self.inner.unsent.load(Ordering::SeqCst)
    }

    /// Waits until everything queued so far was sent or dropped (`FlushAsync`); false when the time ran out.
    pub async fn flush(&self, timeout: Duration, also_busy: impl Fn() -> bool) -> bool {
        let end = Instant::now() + timeout;
        while self.unsent() > 0 || also_busy() {
            if Instant::now() > end {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        true
    }

    /// Ends the queue: nothing more is sent, what waits is dropped.
    pub fn dispose(&self) {
        if self.inner.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut items) = self.inner.items.lock() {
            let dropped = items.len();
            items.clear();
            self.inner.unsent.fetch_sub(dropped, Ordering::SeqCst);
        }
        self.inner.cancel.cancel();
    }

    /// The queue was ended.
    pub fn is_disposed(&self) -> bool {
        self.inner.disposed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sends_in_order_with_spacing_and_drops_the_oldest() {
        let queue = SendQueue::new(3);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (sink, wait) = (sent.clone(), gate.clone());
        for n in 1..=5 {
            queue.push(n);
        }
        assert_eq!(queue.unsent(), 3, "the oldest two were dropped");
        queue.start(Duration::from_millis(30), move |n: i32, _| {
            let sink = sink.clone();
            let wait = wait.clone();
            async move {
                if n == 3 {
                    let _ = wait.acquire().await;
                }
                sink.lock().unwrap().push(n);
            }
        });
        gate.add_permits(1);
        let started = Instant::now();
        assert!(queue.flush(Duration::from_secs(5), || false).await);
        assert_eq!(*sent.lock().unwrap(), [3, 4, 5]);
        assert!(started.elapsed() >= Duration::from_millis(55), "spaced: {:?}", started.elapsed());
        queue.dispose();
        queue.push(9);
        assert_eq!(queue.unsent(), 0);
    }
}
