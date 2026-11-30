//! Processes on Linux, read from `/proc` (`TrebuchetOsLinux.cs` reads the parent from `/proc/<pid>/stat` the same way).

use rustix::process::{Pid, Signal};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The fields of `/proc/<pid>/stat` this crate uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stat {
    pub pid: u32,
    pub comm: String,
    pub state: char,
    pub parent_pid: u32,
    /// User and system time in clock ticks.
    pub cpu_ticks: u64,
    /// Start in clock ticks after boot.
    pub start_ticks: u64,
}

/// Parses `/proc/<pid>/stat`; the name in parentheses may itself contain spaces and parentheses.
pub(crate) fn parse_stat(text: &str) -> Option<Stat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let pid = text[..open].trim().parse().ok()?;
    let comm = text.get(open + 1..close)?.to_string();
    // Field 3 (state) is rest[0], so field n is rest[n - 3].
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    let field = |n: usize| rest.get(n - 3).copied();
    Some(Stat {
        pid,
        comm,
        state: field(3)?.chars().next()?,
        parent_pid: field(4)?.parse().ok()?,
        cpu_ticks: field(14)?.parse::<u64>().ok()? + field(15)?.parse::<u64>().ok()?,
        start_ticks: field(22)?.parse().ok()?,
    })
}

pub(crate) fn stat(pid: u32) -> Option<Stat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn ticks_per_second() -> u64 {
    rustix::param::clock_ticks_per_second().max(1)
}

fn boot_time() -> Option<SystemTime> {
    static BOOT: OnceLock<Option<SystemTime>> = OnceLock::new();
    *BOOT.get_or_init(|| {
        let text = fs::read_to_string("/proc/stat").ok()?;
        let seconds = text.lines().find_map(|line| line.strip_prefix("btime "))?.trim().parse::<u64>().ok()?;
        Some(UNIX_EPOCH + Duration::from_secs(seconds))
    })
}

pub(crate) fn ticks_to_duration(ticks: u64) -> Duration {
    let per_second = ticks_per_second();
    Duration::from_secs(ticks / per_second) + Duration::from_nanos((ticks % per_second) * 1_000_000_000 / per_second)
}

/// Start time from the boot time and the start ticks.
pub(crate) fn start_time_of(stat: &Stat) -> Option<SystemTime> {
    Some(boot_time()? + ticks_to_duration(stat.start_ticks))
}

/// Executable of the process (`/proc/<pid>/exe`); unreadable for processes of other users.
pub(crate) fn executable(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// File name of the executable, else `argv[0]`, else the (15 character) `comm` name.
pub(crate) fn name_of(stat: &Stat, executable: Option<&Path>) -> String {
    if let Some(name) = executable.and_then(Path::file_name) {
        return name.to_string_lossy().into_owned();
    }
    if let Ok(cmdline) = fs::read(format!("/proc/{}/cmdline", stat.pid))
        && let Some(first) = cmdline.split(|&b| b == 0).next().filter(|a| !a.is_empty())
        && let Some(name) = Path::new(&*String::from_utf8_lossy(first)).file_name()
    {
        return name.to_string_lossy().into_owned();
    }
    stat.comm.clone()
}

/// Every process with its `stat` (zombies included).
pub(crate) fn all() -> io::Result<Vec<Stat>> {
    let mut result = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if let Some(stat) = stat(pid) {
            result.push(stat);
        }
    }
    Ok(result)
}

/// Running (not exited, not a zombie waiting for its parent).
pub(crate) fn is_alive(pid: u32) -> bool {
    pid != 0 && stat(pid).is_some_and(|s| s.state != 'Z' && s.state != 'X')
}

fn pid_of(pid: u32) -> io::Result<Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("Invalid process id {pid}")))
}

/// SIGKILL; a process that is gone is not an error.
pub(crate) fn kill(pid: u32) -> io::Result<()> {
    match rustix::process::kill_process(pid_of(pid)?, Signal::KILL) {
        Ok(()) => Ok(()),
        Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The process first, then every descendant that started after its parent (`Process.Kill(true)` on Unix).
pub(crate) fn kill_tree(pid: u32) -> io::Result<()> {
    let root = stat(pid);
    let mut first_error = kill(pid).err();
    let processes = all()?;
    let mut visited = HashSet::from([pid]);
    let mut pending = vec![(pid, root.map(|s| s.start_ticks))];
    while let Some((parent, parent_start)) = pending.pop() {
        for child in processes.iter().filter(|p| p.parent_pid == parent) {
            if !visited.insert(child.pid) || parent_start.is_none_or(|start| child.start_ticks < start) {
                continue;
            }
            if let Err(error) = kill(child.pid) {
                first_error.get_or_insert(error);
            }
            pending.push((child.pid, Some(child.start_ticks)));
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Nice value of the process.
pub(crate) fn nice(pid: u32) -> io::Result<i32> {
    Ok(rustix::process::getpriority_process(Some(pid_of(pid)?))?)
}

/// Sets the nice value (lower than 0 needs privileges).
pub(crate) fn set_nice(pid: u32, value: i32) -> io::Result<()> {
    Ok(rustix::process::setpriority_process(Some(pid_of(pid)?), value)?)
}

/// CPU affinity of the first 64 processors as a mask.
pub(crate) fn affinity(pid: u32) -> io::Result<u64> {
    let set = rustix::thread::sched_getaffinity(Some(pid_of(pid)?))?;
    Ok((0..64usize.min(rustix::thread::CpuSet::MAX_CPU)).filter(|&i| set.is_set(i)).fold(0u64, |m, i| m | 1 << i))
}

/// Sets the CPU affinity from a mask (an empty mask is refused by the kernel).
pub(crate) fn set_affinity(pid: u32, mask: u64) -> io::Result<()> {
    let mut set = rustix::thread::CpuSet::new();
    for i in (0..64usize.min(rustix::thread::CpuSet::MAX_CPU)).filter(|&i| mask & (1 << i) != 0) {
        set.set(i);
    }
    Ok(rustix::thread::sched_setaffinity(Some(pid_of(pid)?), &set)?)
}

/// Resident set size and its peak in bytes (`VmRSS`, `VmHWM`).
pub(crate) fn memory(pid: u32) -> Option<(u64, u64)> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = |key: &str| {
        status.lines().find_map(|l| l.strip_prefix(key))?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()
    };
    let current = kib("VmRSS:")?;
    Some((current * 1024, kib("VmHWM:").unwrap_or(current) * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stat_with_odd_names() {
        let line = "1234 (my (odd) name) S 1 1234 1234 0 -1 4194560 100 0 0 0 7 3 0 0 20 0 1 0 4242 1000 50";
        let stat = parse_stat(line).unwrap();
        assert_eq!(stat.pid, 1234);
        assert_eq!(stat.comm, "my (odd) name");
        assert_eq!(stat.state, 'S');
        assert_eq!(stat.parent_pid, 1);
        assert_eq!(stat.cpu_ticks, 10);
        assert_eq!(stat.start_ticks, 4242);
        assert!(parse_stat("garbage").is_none());
    }

    #[test]
    fn reads_the_own_process() {
        let own = stat(std::process::id()).unwrap();
        assert_eq!(own.pid, std::process::id());
        assert!(is_alive(own.pid));
        assert!(start_time_of(&own).unwrap() <= SystemTime::now() + Duration::from_secs(2));
        assert!(memory(own.pid).unwrap().0 > 0);
        assert!(affinity(own.pid).unwrap() != 0);
        assert_eq!(nice(own.pid).unwrap(), nice(own.pid).unwrap());
    }
}
