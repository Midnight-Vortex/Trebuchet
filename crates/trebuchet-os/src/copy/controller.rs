//! `CopyConcurrencyController`: how many files the copy engine copies at once, adjusted every second from the system
//! load and the measured I/O latency.

use crate::metrics::CopyLoad;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// CPU load from which the copy backs off (80 %).
pub const HIGH_CPU: f64 = 0.80;
/// Memory load from which the copy backs off (85 %).
pub const HIGH_MEMORY: f64 = 0.85;
/// Free RAM below which the copy backs off (1 GiB).
pub const LOW_AVAILABLE_MEMORY: u64 = 1024 * 1024 * 1024;
/// Mean I/O latency from which the copy backs off (40 ms).
pub const SLOW_IO_MS: f64 = 40.0;
/// CPU load up to which a sample is quiet (60 %).
pub const QUIET_CPU: f64 = 0.60;
/// Memory load up to which a sample is quiet (75 %).
pub const QUIET_MEMORY: f64 = 0.75;
/// Free RAM from which a sample is quiet (1.5 GiB).
pub const QUIET_AVAILABLE_MEMORY: u64 = 1536 * 1024 * 1024;
/// Mean I/O latency up to which a sample is quiet (15 ms).
pub const QUIET_IO_MS: f64 = 15.0;

/// The adaptive limit of concurrent file copies: 4 to 8.
///
/// * Load (CPU ≥ 80 %, memory ≥ 85 %, free RAM < 1 GiB or I/O ≥ 40 ms): two fewer, at least 4.
/// * Two quiet samples in a row (CPU ≤ 60 %, memory ≤ 75 %, free RAM ≥ 1.5 GiB and I/O ≤ 15 ms): one more, at most 8.
///   Without an I/O measurement a sample is never quiet (no speculative ramp-up).
/// * Unknown CPU or memory figures: back to 4.
#[derive(Debug)]
pub struct CopyConcurrencyController {
    limit: AtomicUsize,
    quiet_samples: AtomicU32,
}

impl Default for CopyConcurrencyController {
    fn default() -> Self {
        Self::new()
    }
}

impl CopyConcurrencyController {
    /// Fewest concurrent files.
    pub const MINIMUM: usize = 4;
    /// Most concurrent files.
    pub const MAXIMUM: usize = 8;

    /// Starts at [`Self::MINIMUM`].
    pub fn new() -> Self {
        Self { limit: AtomicUsize::new(Self::MINIMUM), quiet_samples: AtomicU32::new(0) }
    }

    /// The current limit.
    pub fn limit(&self) -> usize {
        self.limit.load(Ordering::Acquire)
    }

    /// `Update`: one sample of the system load and the mean I/O latency of the last interval (`None` when no I/O was
    /// measured). Called from one thread at a time.
    pub fn update(&self, load: CopyLoad, io_milliseconds: Option<f64>) {
        let (Some(cpu), Some(memory)) = (load.cpu, load.memory) else {
            self.quiet_samples.store(0, Ordering::Relaxed);
            self.limit.store(Self::MINIMUM, Ordering::Release);
            return;
        };
        let limit = self.limit();
        if cpu >= HIGH_CPU
            || memory >= HIGH_MEMORY
            || load.available_memory < LOW_AVAILABLE_MEMORY
            || io_milliseconds.is_some_and(|ms| ms >= SLOW_IO_MS)
        {
            self.quiet_samples.store(0, Ordering::Relaxed);
            self.limit.store(Self::MINIMUM.max(limit.saturating_sub(2)), Ordering::Release);
        } else if cpu <= QUIET_CPU
            && memory <= QUIET_MEMORY
            && load.available_memory >= QUIET_AVAILABLE_MEMORY
            && io_milliseconds.is_some_and(|ms| ms <= QUIET_IO_MS)
        {
            let quiet = self.quiet_samples.load(Ordering::Relaxed) + 1;
            if quiet < 2 {
                self.quiet_samples.store(quiet, Ordering::Relaxed);
                return;
            }
            self.quiet_samples.store(0, Ordering::Relaxed);
            self.limit.store(Self::MAXIMUM.min(limit + 1), Ordering::Release);
        } else {
            self.quiet_samples.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The controller checks of `DirectoryCopyChecks`.
    #[test]
    fn adapts_between_four_and_eight() {
        let quiet = CopyLoad { cpu: Some(0.20), memory: Some(0.40), available_memory: 4 * 1024 * 1024 * 1024 };
        let controller = CopyConcurrencyController::new();
        assert_eq!(controller.limit(), 4, "adaptive copy starts with four files");
        controller.update(quiet, Some(2.0));
        assert_eq!(controller.limit(), 4, "one quiet sample does not increase load immediately");
        controller.update(quiet, Some(2.0));
        assert_eq!(controller.limit(), 5, "sustained headroom increases parallelism by one");
        for _ in 0..20 {
            controller.update(quiet, Some(2.0));
        }
        assert_eq!(controller.limit(), 8, "adaptive copying never exceeds eight files");
        controller.update(CopyLoad { cpu: Some(0.95), ..quiet }, Some(2.0));
        assert_eq!(controller.limit(), 6, "high system CPU load reduces concurrency");
        controller.update(CopyLoad { memory: Some(0.95), ..quiet }, Some(2.0));
        assert_eq!(controller.limit(), 4, "high memory load returns to four files");
        for _ in 0..8 {
            controller.update(quiet, Some(2.0));
        }
        controller.update(quiet, Some(80.0));
        assert_eq!(controller.limit(), 6, "slow actual I/O reduces concurrency independently of CPU");
        controller.update(CopyLoad { available_memory: 512 * 1024 * 1024, ..quiet }, Some(2.0));
        assert_eq!(controller.limit(), 4, "low available RAM reduces concurrency");
        for _ in 0..8 {
            controller.update(quiet, Some(2.0));
        }
        controller.update(CopyLoad::default(), Some(2.0));
        assert_eq!(controller.limit(), 4, "unavailable system metrics fall back to four files");
        for _ in 0..8 {
            controller.update(quiet, None);
        }
        assert_eq!(controller.limit(), 4, "no I/O measurements means no speculative ramp-up");
    }

    #[test]
    fn a_middle_sample_resets_the_quiet_streak() {
        let quiet = CopyLoad { cpu: Some(0.20), memory: Some(0.40), available_memory: 4 * 1024 * 1024 * 1024 };
        let controller = CopyConcurrencyController::new();
        controller.update(quiet, Some(2.0));
        controller.update(CopyLoad { cpu: Some(0.70), ..quiet }, Some(2.0));
        controller.update(quiet, Some(2.0));
        assert_eq!(controller.limit(), 4);
        controller.update(quiet, Some(2.0));
        assert_eq!(controller.limit(), 5);
    }
}
