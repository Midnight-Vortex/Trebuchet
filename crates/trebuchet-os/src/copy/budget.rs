//! `TransferBudget`: one token bucket shared by all workers of a copy, with a small burst that does not grow while
//! idle.

use super::{CopyError, sleep_cancellable};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Smallest wait worth sleeping (10 ms).
const MIN_DELAY_SECONDS: f64 = 0.010;

#[derive(Debug)]
pub(crate) struct TransferBudget {
    bytes_per_second: f64,
    burst_seconds: f64,
    clock: Instant,
    reserved_until: Mutex<f64>,
}

impl TransferBudget {
    pub(crate) fn new(bytes_per_second: u64, burst_bytes: u64) -> Self {
        Self {
            bytes_per_second: bytes_per_second as f64,
            burst_seconds: burst_bytes as f64 / bytes_per_second as f64,
            clock: Instant::now(),
            reserved_until: Mutex::new(0.0),
        }
    }

    /// Reserves `bytes` at `now` (seconds of the budget clock) and returns how long the caller has to wait.
    pub(crate) fn delay_at(&self, bytes: usize, now: f64) -> f64 {
        let mut until = self.reserved_until.lock().unwrap_or_else(PoisonError::into_inner);
        *until = until.max(now) + bytes as f64 / self.bytes_per_second;
        *until - now - self.burst_seconds
    }

    /// `Reserve`: waits until `bytes` fit into the budget (waits under 10 ms are skipped).
    pub(crate) fn reserve(&self, bytes: usize, stop: &CancellationToken) -> Result<(), CopyError> {
        let delay = self.delay_at(bytes, self.clock.elapsed().as_secs_f64());
        if delay >= MIN_DELAY_SECONDS {
            sleep_cancellable(Duration::from_secs_f64(delay), stop)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1_000_000;

    #[test]
    fn burst_then_rate_limit() {
        // 100 MB/s with a 4 MB burst.
        let budget = TransferBudget::new(100 * MB as u64, 4 * MB as u64);
        assert!(budget.delay_at(MB, 0.0) < 0.0, "1 MB fits into the burst");
        assert!(budget.delay_at(2 * MB, 0.0) < 0.0, "3 MB still fit");
        let delay = budget.delay_at(3 * MB, 0.0);
        assert!((delay - 0.02).abs() < 1e-9, "6 MB reserved, 4 MB burst: 20 ms to wait, got {delay}");
    }

    #[test]
    fn idle_time_does_not_build_up_credit() {
        let budget = TransferBudget::new(100 * MB as u64, 4 * MB as u64);
        // After 10 s of idling a 50 MB transfer still has to wait for all but the burst.
        let delay = budget.delay_at(50 * MB, 10.0);
        assert!((delay - 0.46).abs() < 1e-9, "got {delay}");
    }

    #[test]
    fn budget_is_shared_between_callers() {
        let budget = TransferBudget::new(100 * MB as u64, 0);
        let first = budget.delay_at(10 * MB, 0.0);
        let second = budget.delay_at(10 * MB, 0.0);
        assert!((first - 0.1).abs() < 1e-9 && (second - 0.2).abs() < 1e-9, "{first} {second}");
    }

    #[test]
    fn reserve_waits_and_can_be_cancelled() {
        let budget = TransferBudget::new(10 * MB as u64, 0);
        let stop = CancellationToken::new();
        let started = Instant::now();
        budget.reserve(MB / 2, &stop).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(45));
        stop.cancel();
        assert!(matches!(budget.reserve(10 * MB, &stop), Err(CopyError::Cancelled)));
    }
}
