//! The bounded queue between the producer and the workers (`Channel.CreateBounded`, `FullMode.Wait`, single writer).

use super::{CopyError, POLL};
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
struct State<T> {
    items: VecDeque<T>,
    closed: bool,
}

#[derive(Debug)]
pub(crate) struct BoundedQueue<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
    capacity: usize,
}

impl<T> BoundedQueue<T> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State { items: VecDeque::new(), closed: false }),
            changed: Condvar::new(),
            capacity: capacity.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `WriteAsync`: waits while the queue is full.
    pub(crate) fn push(&self, item: T, stop: &CancellationToken) -> Result<(), CopyError> {
        let mut state = self.lock();
        while state.items.len() >= self.capacity {
            if stop.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            state = self.changed.wait_timeout(state, POLL).unwrap_or_else(PoisonError::into_inner).0;
        }
        state.items.push_back(item);
        self.changed.notify_all();
        Ok(())
    }

    /// `Writer.TryComplete`: no more items will come.
    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// `WaitToReadAsync`: `true` when an item is there, `false` when the queue is closed and empty.
    pub(crate) fn wait_to_read(&self, stop: &CancellationToken) -> Result<bool, CopyError> {
        let mut state = self.lock();
        loop {
            if stop.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            if !state.items.is_empty() {
                return Ok(true);
            }
            if state.closed {
                return Ok(false);
            }
            state = self.changed.wait_timeout(state, POLL).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// `Reader.Completion.IsCompleted`: closed and empty.
    pub(crate) fn is_completed(&self) -> bool {
        let state = self.lock();
        state.closed && state.items.is_empty()
    }

    /// `TryRead`.
    pub(crate) fn try_pop(&self) -> Option<T> {
        let item = self.lock().items.pop_front();
        if item.is_some() {
            self.changed.notify_all();
        }
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_fifo_with_completion() {
        let queue = BoundedQueue::new(2);
        let stop = CancellationToken::new();
        queue.push(1, &stop).unwrap();
        queue.push(2, &stop).unwrap();
        assert!(queue.wait_to_read(&stop).unwrap());
        assert_eq!(queue.try_pop(), Some(1));
        queue.close();
        assert!(!queue.is_completed());
        assert_eq!(queue.try_pop(), Some(2));
        assert!(queue.is_completed());
        assert!(!queue.wait_to_read(&stop).unwrap());
        assert_eq!(queue.try_pop(), None);
    }

    #[test]
    fn a_full_queue_waits_for_room_or_cancellation() {
        let queue = BoundedQueue::new(1);
        let stop = CancellationToken::new();
        queue.push(1, &stop).unwrap();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| queue.push(2, &stop));
            std::thread::sleep(std::time::Duration::from_millis(30));
            assert_eq!(queue.try_pop(), Some(1));
            writer.join().unwrap().unwrap();
        });
        assert_eq!(queue.try_pop(), Some(2));
        queue.push(3, &stop).unwrap();
        stop.cancel();
        assert!(matches!(queue.push(4, &stop), Err(CopyError::Cancelled)));
        assert!(matches!(queue.wait_to_read(&stop), Err(CopyError::Cancelled)));
    }
}
