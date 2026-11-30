//! The copy engine for save and profile migrations (port of `TrebuchetLib/DirectoryCopy.cs`,
//! `CopyConcurrencyController.cs` and `Tools.DeepCopyAsync`/`DirectorySize`).
//!
//! * One copy job at a time in the whole process (a global gate); a waiting job can be cancelled.
//! * 4 to 8 file workers, adjusted every second from the system load and the measured I/O latency
//!   ([`CopyConcurrencyController`]); a lowered limit lets files in flight finish and then parks the extra workers.
//! * One token bucket of 300,000,000 B/s shared by all workers, with a 4 MiB burst that does not grow while idle.
//! * One 256 KiB buffer per worker. Each file is written to `<target>.<guid>.copying`, flushed to the disk, gets the
//!   last-write time of the source and is then moved over the target.
//! * Progress (0 to 1) at most every 100 ms, monotonic, below 1 until the job is complete, then exactly 1.
//! * Cancellation or the failure of any worker stops all workers; every temporary file is removed. A failure is
//!   reported with the original I/O error, not as a cancellation.
//! * Directory junctions and links are not traversed; an optional skip predicate leaves out folders (`ExtractedMods`).
//! * Source and destination must not overlap; a link at a destination path (the destination folder included) is
//!   never written through.

mod budget;
mod controller;
mod queue;

pub use crate::metrics::CopyLoad;
pub use controller::CopyConcurrencyController;

use crate::metrics::SystemLoadProbe;
use budget::TransferBudget;
use queue::BoundedQueue;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// The shared transfer budget: 300,000,000 bytes per second (`DirectoryCopy.BytesPerSecond`).
pub const BYTES_PER_SECOND: u64 = 300 * 1000 * 1000;
/// Burst the budget allows without waiting: 4 MiB.
pub const BURST_BYTES: u64 = 4 * 1024 * 1024;
/// Most files copied at once (`DirectoryCopy.MaxConcurrentFiles`).
pub const MAX_CONCURRENT_FILES: usize = CopyConcurrencyController::MAXIMUM;
/// Transfer buffer of one worker: 256 KiB.
pub const BUFFER_SIZE: usize = 256 * 1024;
/// How often the load is sampled and the worker limit adjusted: every second.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
/// Shortest time between two progress reports: 100 ms (at most 10 per second).
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Extension of the temporary file of a file in flight.
pub const TEMP_EXTENSION: &str = "copying";
/// How long a parked worker waits before it checks the limit again (50 ms).
const PARK_DELAY: Duration = Duration::from_millis(50);
/// Granularity of cancellable waits.
pub(crate) const POLL: Duration = Duration::from_millis(10);

/// Progress callback, called from the worker threads with values from 0 to 1.
pub type ProgressFn = Arc<dyn Fn(f64) + Send + Sync>;
/// Skip predicate: folders it returns true for are left out with everything in them.
pub type SkipFn = Arc<dyn Fn(&Path) -> bool + Send + Sync>;
/// Source of the system load (normally a [`SystemLoadProbe`]).
pub type LoadSampler = Box<dyn FnMut() -> CopyLoad + Send>;

/// Options of a copy job.
#[derive(Default)]
pub struct CopyOptions {
    /// Progress from 0 to 1 (`IProgress<double>`), called on the worker threads.
    pub progress: Option<ProgressFn>,
    /// Folders to leave out.
    pub skip: Option<SkipFn>,
    /// The load sampler; `None` uses a [`SystemLoadProbe`] (tests inject their own, `CopyWithLoadAsync`).
    pub load: Option<LoadSampler>,
    /// Interval of the load samples; `None` is [`SAMPLE_INTERVAL`].
    pub sample_interval: Option<Duration>,
}

impl CopyOptions {
    /// Options with only a progress callback.
    pub fn with_progress(progress: impl Fn(f64) + Send + Sync + 'static) -> Self {
        Self { progress: Some(Arc::new(progress)), ..Self::default() }
    }
}

/// Why a copy did not complete.
#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    /// The token was cancelled (`OperationCanceledException`).
    #[error("The copy was cancelled.")]
    Cancelled,
    /// Source and destination are the same folder or one contains the other.
    #[error("Source and destination directories must not overlap.")]
    Overlap,
    /// A link sits where a file or folder would be written.
    #[error("Cannot overwrite a linked destination: {}", .0.display())]
    LinkedDestination(PathBuf),
    /// Reading, writing or listing failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl CopyError {
    /// The job was cancelled rather than failed.
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

/// `DirectoryCopy.CopyAsync` (and `Tools.DeepCopyAsync`): copies the contents of `source` into `destination` on the
/// blocking thread pool of the current Tokio runtime. A token cancelled before the start creates nothing; dropping
/// the future cancels the job.
pub async fn copy_directory(
    source: impl Into<PathBuf>,
    destination: impl Into<PathBuf>,
    token: CancellationToken,
    options: CopyOptions,
) -> Result<(), CopyError> {
    if token.is_cancelled() {
        return Err(CopyError::Cancelled);
    }
    let (source, destination) = (source.into(), destination.into());
    let job = token.child_token();
    let _cancel_on_drop = job.clone().drop_guard();
    tokio::task::spawn_blocking(move || copy_directory_blocking(&source, &destination, &job, options))
        .await
        .unwrap_or_else(|error| Err(CopyError::Io(io::Error::other(error))))
}

/// [`copy_directory`] on the calling thread: waits for the global gate, then copies with its own worker threads.
pub fn copy_directory_blocking(
    source: &Path,
    destination: &Path,
    token: &CancellationToken,
    options: CopyOptions,
) -> Result<(), CopyError> {
    let _gate = GATE.acquire(token)?;
    copy_core(source, destination, token, options)
}

/// One entry below a folder (`FileSystemInfo` of `DirectoryCopy.Entries`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Full path of the entry.
    pub path: PathBuf,
    /// A folder (`DirectoryInfo`) rather than a file.
    pub is_dir: bool,
    /// Size of a file in bytes (0 for folders). A file link counts with the size of its target.
    pub len: u64,
}

/// `DirectoryCopy.Entries`: every file and folder below `directory`, depth first, a folder before its contents.
/// Folders that are junctions or links are left out (never traversed), and so are folders `skip` returns true for.
/// File links are listed (their contents are copied). A cancelled token ends the walk with [`CopyError::Cancelled`].
pub fn entries<'a>(
    directory: &Path,
    token: Option<&'a CancellationToken>,
    skip: Option<&'a (dyn Fn(&Path) -> bool + Send + Sync)>,
) -> Entries<'a> {
    Entries { stack: Vec::new(), pending: Some(directory.to_path_buf()), token, skip, failed: false }
}

/// Iterator of [`entries`].
pub struct Entries<'a> {
    stack: Vec<fs::ReadDir>,
    pending: Option<PathBuf>,
    token: Option<&'a CancellationToken>,
    skip: Option<&'a (dyn Fn(&Path) -> bool + Send + Sync)>,
    failed: bool,
}

impl Entries<'_> {
    fn fail(&mut self, error: CopyError) -> Option<Result<Entry, CopyError>> {
        self.failed = true;
        Some(Err(error))
    }
}

impl Iterator for Entries<'_> {
    type Item = Result<Entry, CopyError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        if let Some(folder) = self.pending.take() {
            match fs::read_dir(&folder) {
                Ok(listing) => self.stack.push(listing),
                Err(error) => return self.fail(error.into()),
            }
        }
        loop {
            let entry = match self.stack.last_mut()?.next() {
                None => {
                    self.stack.pop();
                    continue;
                }
                Some(Err(error)) => return self.fail(error.into()),
                Some(Ok(entry)) => entry,
            };
            if self.token.is_some_and(CancellationToken::is_cancelled) {
                return self.fail(CopyError::Cancelled);
            }
            let path = entry.path();
            let kind = match classify(&path) {
                Ok(kind) => kind,
                Err(error) => return self.fail(error.into()),
            };
            match kind {
                Kind::LinkedFolder => continue,
                Kind::Folder => {
                    if self.skip.is_some_and(|skip| skip(&path)) {
                        continue;
                    }
                    self.pending = Some(path.clone());
                    return Some(Ok(Entry { path, is_dir: true, len: 0 }));
                }
                Kind::File(len) => return Some(Ok(Entry { path, is_dir: false, len })),
            }
        }
    }
}

enum Kind {
    Folder,
    LinkedFolder,
    File(u64),
}

/// Folder, linked folder (junction, directory link) or file, judged on the entry itself like
/// `FileSystemInfo.Attributes`.
fn classify(path: &Path) -> io::Result<Kind> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attributes = metadata.file_attributes();
        let reparse = attributes & 0x400 != 0;
        if attributes & 0x10 != 0 {
            return Ok(if reparse { Kind::LinkedFolder } else { Kind::Folder });
        }
        let len = if reparse { fs::metadata(path).map_or(metadata.len(), |m| m.len()) } else { metadata.len() };
        Ok(Kind::File(len))
    }
    #[cfg(not(windows))]
    {
        if metadata.file_type().is_symlink() {
            return Ok(match fs::metadata(path) {
                Ok(target) if target.is_dir() => Kind::LinkedFolder,
                Ok(target) => Kind::File(target.len()),
                Err(_) => Kind::File(metadata.len()),
            });
        }
        Ok(if metadata.is_dir() { Kind::Folder } else { Kind::File(metadata.len()) })
    }
}

/// `Tools.DirectorySize`: bytes of all files below `folder`, without entering junctions or links (no cycles through
/// imported profiles).
pub fn directory_size(folder: &Path) -> io::Result<u64> {
    let mut size = 0u64;
    for entry in entries(folder, None, None) {
        match entry {
            Ok(entry) => size += entry.len,
            Err(CopyError::Io(error)) => return Err(error),
            Err(other) => return Err(io::Error::other(other)),
        }
    }
    Ok(size)
}

/// Files and bytes below `folder` as the copy sees them (`ProfileDirectoryMove.Measure`): same skip rule, same links.
pub fn measure(
    folder: &Path,
    token: Option<&CancellationToken>,
    skip: Option<&(dyn Fn(&Path) -> bool + Send + Sync)>,
) -> Result<(u64, u64), CopyError> {
    let (mut files, mut bytes) = (0u64, 0u64);
    for entry in entries(folder, token, skip) {
        let entry = entry?;
        if !entry.is_dir {
            files += 1;
            bytes += entry.len;
        }
    }
    Ok((files, bytes))
}

/// Waits up to `duration`, in short steps so that `stop` ends the wait at once.
pub(crate) fn sleep_cancellable(duration: Duration, stop: &CancellationToken) -> Result<(), CopyError> {
    let deadline = Instant::now() + duration;
    loop {
        if stop.is_cancelled() {
            return Err(CopyError::Cancelled);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        std::thread::sleep((deadline - now).min(POLL));
    }
}

/// `CopyGate`: one copy job at a time in this process.
struct Gate {
    busy: Mutex<bool>,
    freed: Condvar,
}

static GATE: Gate = Gate { busy: Mutex::new(false), freed: Condvar::new() };

struct GateGuard(&'static Gate);

impl Gate {
    fn acquire(&'static self, token: &CancellationToken) -> Result<GateGuard, CopyError> {
        let mut busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if token.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            if !*busy {
                *busy = true;
                return Ok(GateGuard(self));
            }
            busy = self.freed.wait_timeout(busy, POLL).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.0.freed.notify_all();
    }
}

/// State shared by the threads of one job.
struct Job<'a> {
    source: &'a Path,
    destination: &'a Path,
    stop: CancellationToken,
    queue: BoundedQueue<(PathBuf, PathBuf)>,
    controller: CopyConcurrencyController,
    budget: TransferBudget,
    failure: Mutex<Option<CopyError>>,
    total: u64,
    copied: AtomicU64,
    clock: Instant,
    last_report: Mutex<Duration>,
    progress: Option<ProgressFn>,
    skip: Option<SkipFn>,
    /// Seconds spent in reads and writes and their number since the last load sample.
    io: Mutex<(f64, u64)>,
}

fn copy_core(
    source: &Path,
    destination: &Path,
    token: &CancellationToken,
    options: CopyOptions,
) -> Result<(), CopyError> {
    let source = crate::path::full_path(source)?;
    let destination = crate::path::full_path(destination)?;
    if crate::path::overlaps(&source, &destination) {
        return Err(CopyError::Overlap);
    }
    if token.is_cancelled() {
        return Err(CopyError::Cancelled);
    }
    let CopyOptions { progress, skip, load, sample_interval } = options;

    // Stream the metadata; never keep one entry per file of a possibly huge mod cache.
    let mut total = 0u64;
    let mut file_count = 0usize;
    for entry in entries(&source, Some(token), skip.as_deref()) {
        let entry = entry?;
        if !entry.is_dir {
            total = total.checked_add(entry.len).ok_or_else(|| io::Error::other("Total size overflows"))?;
            file_count = (file_count + 1).min(MAX_CONCURRENT_FILES);
        }
    }

    // The destination itself counts too: a link there would put every file somewhere else.
    if crate::links::is_reparse_point(&destination) {
        return Err(CopyError::LinkedDestination(destination));
    }
    fs::create_dir_all(&destination)?;
    let workers = file_count.max(1);
    let job = Job {
        source: &source,
        destination: &destination,
        stop: token.child_token(),
        queue: BoundedQueue::new(workers * 4),
        controller: CopyConcurrencyController::new(),
        budget: TransferBudget::new(BYTES_PER_SECOND, BURST_BYTES),
        failure: Mutex::new(None),
        total,
        copied: AtomicU64::new(0),
        clock: Instant::now(),
        last_report: Mutex::new(Duration::ZERO),
        progress,
        skip,
        io: Mutex::new((0.0, 0)),
    };
    let monitor_stop = job.stop.child_token();
    let mut sampler = load.unwrap_or_else(|| {
        let mut probe = SystemLoadProbe::new();
        Box::new(move || probe.read())
    });
    let interval = sample_interval.unwrap_or(SAMPLE_INTERVAL);

    std::thread::scope(|scope| {
        let job = &job;
        let monitor_stop = &monitor_stop;
        let monitor = scope.spawn(move || job.monitor_load(&mut sampler, interval, monitor_stop));
        let mut stages = vec![scope.spawn(move || job.run_stage(|| job.produce()))];
        for worker in 0..workers {
            stages.push(scope.spawn(move || job.run_stage(|| job.consume(worker))));
        }
        for stage in stages {
            let _ = stage.join();
        }
        monitor_stop.cancel();
        let _ = monitor.join();
    });

    // Every worker has cleaned up; report the I/O failure instead of a peer's cancellation.
    if let Some(failure) = job.failure.lock().unwrap_or_else(PoisonError::into_inner).take() {
        return Err(failure);
    }
    if job.stop.is_cancelled() || token.is_cancelled() {
        return Err(CopyError::Cancelled);
    }
    if let Some(progress) = &job.progress {
        progress(1.0);
    }
    Ok(())
}

impl Job<'_> {
    /// `RunStage`: a failure (or a panic) is recorded unless it is the cancellation it caused, then all stop.
    fn run_stage(&self, stage: impl FnOnce() -> Result<(), CopyError>) {
        let result = catch_unwind(AssertUnwindSafe(stage))
            .unwrap_or_else(|_| Err(CopyError::Io(io::Error::other("A copy worker panicked"))));
        if let Err(error) = result {
            if !error.is_cancelled() || !self.stop.is_cancelled() {
                self.failure.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(error);
            }
            self.stop.cancel();
        }
    }

    /// `MonitorLoad`: a baseline sample first, then one sample per interval with the mean I/O latency.
    fn monitor_load(&self, sampler: &mut LoadSampler, interval: Duration, stop: &CancellationToken) {
        sampler();
        while sleep_cancellable(interval, stop).is_ok() {
            let latency = {
                let mut io = self.io.lock().unwrap_or_else(PoisonError::into_inner);
                let latency = (io.1 > 0).then(|| 1000.0 * io.0 / io.1 as f64);
                *io = (0.0, 0);
                latency
            };
            self.controller.update(sampler(), latency);
        }
    }

    fn record_io(&self, started: Instant) {
        let mut io = self.io.lock().unwrap_or_else(PoisonError::into_inner);
        io.0 += started.elapsed().as_secs_f64();
        io.1 += 1;
    }

    /// `Produce`: creates the folders and queues the files.
    fn produce(&self) -> Result<(), CopyError> {
        let result = (|| {
            for entry in entries(self.source, Some(&self.stop), self.skip.as_deref()) {
                let entry = entry?;
                let relative = entry.path.strip_prefix(self.source).map_err(io::Error::other)?;
                let target = self.destination.join(relative);
                if crate::links::is_reparse_point(&target) {
                    return Err(CopyError::LinkedDestination(target));
                }
                if entry.is_dir {
                    fs::create_dir_all(&target)?;
                } else {
                    self.queue.push((entry.path, target), &self.stop)?;
                }
            }
            Ok(())
        })();
        self.queue.close();
        result
    }

    /// `Consume`: one worker. Workers at or above the limit finish their file and then wait.
    fn consume(&self, worker: usize) -> Result<(), CopyError> {
        // One reusable buffer per worker: at most 2 MiB of transfer buffers for the entire job.
        let mut buffer = vec![0u8; BUFFER_SIZE];
        while self.queue.wait_to_read(&self.stop)? {
            while worker >= self.controller.limit() {
                if self.queue.is_completed() {
                    return Ok(());
                }
                sleep_cancellable(PARK_DELAY, &self.stop)?;
            }
            let Some((file, target)) = self.queue.try_pop() else { continue };
            if self.stop.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            self.copy_file(&file, &target, &mut buffer)?;
        }
        Ok(())
    }

    fn copy_file(&self, file: &Path, target: &Path, buffer: &mut [u8]) -> Result<(), CopyError> {
        let mut temporary = OsString::from(target.as_os_str());
        temporary.push(format!(".{}.{TEMP_EXTENSION}", uuid::Uuid::new_v4().simple()));
        let temporary = PathBuf::from(temporary);
        let result = self.copy_to_temporary(file, &temporary, buffer).and_then(|modified| {
            if self.stop.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            if let Some(modified) = modified {
                OpenOptions::new().write(true).open(&temporary)?.set_modified(modified)?;
            }
            fs::rename(&temporary, target)?;
            Ok(())
        });
        if fs::symlink_metadata(&temporary).is_ok() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    /// Copies the contents into the new temporary file; returns the last-write time of the source.
    fn copy_to_temporary(
        &self,
        file: &Path,
        temporary: &Path,
        buffer: &mut [u8],
    ) -> Result<Option<std::time::SystemTime>, CopyError> {
        let mut input = open_source(file)?;
        let modified = input.metadata()?.modified().ok();
        let mut output = create_temporary(temporary)?;
        loop {
            if self.stop.is_cancelled() {
                return Err(CopyError::Cancelled);
            }
            let started = Instant::now();
            let read = match input.read(buffer) {
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            self.record_io(started);
            if read == 0 {
                break;
            }
            self.budget.reserve(read, &self.stop)?;
            let started = Instant::now();
            output.write_all(&buffer[..read])?;
            self.record_io(started);
            self.copied.fetch_add(read as u64, Ordering::AcqRel);
            self.report_progress();
        }
        // On the disk before it replaces the target: a profile move deletes the source after the copy.
        output.sync_all()?;
        Ok(modified)
    }

    fn report_progress(&self) {
        let Some(progress) = &self.progress else { return };
        let mut last = self.last_report.lock().unwrap_or_else(PoisonError::into_inner);
        let elapsed = self.clock.elapsed();
        if elapsed.saturating_sub(*last) < PROGRESS_INTERVAL {
            return;
        }
        let copied = self.copied.load(Ordering::Acquire);
        let value = if self.total == 0 { 0.0 } else { (copied as f64 / self.total as f64).min(0.999) };
        progress(value);
        *last = elapsed;
    }
}

/// The source, shared for reading only (`FileShare.Read`): a file being written by another process is not copied.
fn open_source(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1); // FILE_SHARE_READ
    }
    options.open(path)
}

/// The new temporary file, not shared (`FileMode.CreateNew`, `FileShare.None`).
fn create_temporary(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options.open(path)
}

#[cfg(test)]
mod tests;
