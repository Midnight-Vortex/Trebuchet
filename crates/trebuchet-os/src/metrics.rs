//! System load for the copy engine (`CopyLoad` and `CopySystemLoad` in `TrebuchetLib/CopyConcurrencyController.cs`):
//! CPU from `GetSystemTimes`, memory load and free RAM from `GlobalMemoryStatusEx`.

/// One sample of the system load (`CopyLoad`). `None` means the figure is unknown; the copy engine then falls back
/// to four workers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CopyLoad {
    /// CPU load of all processors, 0 to 1.
    pub cpu: Option<f64>,
    /// Memory load, 0 to 1.
    pub memory: Option<f64>,
    /// Free physical memory in bytes.
    pub available_memory: u64,
}

/// Memory figures of the system (`MEMORYSTATUSEX`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStatus {
    /// Memory load in percent (`dwMemoryLoad`).
    pub load_percent: u32,
    /// Installed physical memory in bytes.
    pub total_physical: u64,
    /// Free physical memory in bytes.
    pub available_physical: u64,
}

/// `GlobalMemoryStatusEx`; `None` outside Windows.
pub fn memory_status() -> Option<MemoryStatus> {
    #[cfg(windows)]
    return crate::win::metrics::memory_status().map(|(load_percent, total_physical, available_physical)| {
        MemoryStatus { load_percent, total_physical, available_physical }
    });
    #[cfg(not(windows))]
    None
}

/// Idle, kernel and user time of all processors (100 ns units; kernel includes idle).
fn system_times() -> Option<(u64, u64, u64)> {
    #[cfg(windows)]
    return crate::win::metrics::system_times();
    #[cfg(not(windows))]
    None
}

/// `CopySystemLoad`: CPU load between two calls plus the memory figures. The first call only sets the CPU baseline
/// (its CPU is `None`). Outside Windows every figure is unknown, exactly like the C# version (the copy then keeps
/// four workers).
#[derive(Debug, Clone, Default)]
pub struct SystemLoadProbe {
    previous: Option<(u64, u64)>,
}

impl SystemLoadProbe {
    /// A probe without baseline.
    pub fn new() -> Self {
        Self::default()
    }

    /// `CopySystemLoad.Read`.
    pub fn read(&mut self) -> CopyLoad {
        let Some((idle, kernel, user)) = system_times() else {
            return CopyLoad::default();
        };
        let total = kernel.wrapping_add(user);
        let cpu = self.previous.and_then(|previous| cpu_fraction(previous, (idle, total)));
        self.previous = Some((idle, total));
        match memory_status() {
            Some(memory) => CopyLoad {
                cpu,
                memory: Some(f64::from(memory.load_percent) / 100.0),
                available_memory: memory.available_physical,
            },
            None => CopyLoad::default(),
        }
    }
}

/// CPU load between two `(idle, kernel + user)` samples: `1 - idle delta / total delta`, clamped to 0..1. `None` when
/// the total did not grow or the idle time went backwards.
pub fn cpu_fraction(previous: (u64, u64), current: (u64, u64)) -> Option<f64> {
    let (previous_idle, previous_total) = previous;
    let (idle, total) = current;
    if total <= previous_total || idle < previous_idle {
        return None;
    }
    Some((1.0 - (idle - previous_idle) as f64 / (total - previous_total) as f64).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_fraction_from_two_samples() {
        assert_eq!(cpu_fraction((100, 1000), (150, 1100)), Some(0.5));
        assert_eq!(cpu_fraction((100, 1000), (200, 1100)), Some(0.0));
        assert_eq!(cpu_fraction((100, 1000), (100, 1100)), Some(1.0));
        assert_eq!(cpu_fraction((100, 1000), (150, 1000)), None, "no time passed");
        assert_eq!(cpu_fraction((100, 1000), (90, 1100)), None, "idle went backwards");
    }

    #[test]
    fn probe_gives_valid_figures_on_windows_and_none_elsewhere() {
        let mut probe = SystemLoadProbe::new();
        let first = probe.read();
        assert_eq!(first.cpu, None, "the first sample is the baseline");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let measured = probe.read();
        if cfg!(windows) {
            assert!(measured.cpu.is_some_and(|c| (0.0..=1.0).contains(&c)));
            assert!(measured.memory.is_some_and(|m| (0.0..=1.0).contains(&m)));
            assert!(measured.available_memory > 0);
        } else {
            assert_eq!(measured, CopyLoad::default());
            assert_eq!(memory_status(), None);
        }
    }
}
