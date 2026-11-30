//! Port of `Tests/ConsoleHotkeyChecks/DirectoryCopyChecks.cs` (the controller checks are in `controller.rs`).
//!
//! The copy jobs share the process-wide gate, so these tests take a lock and run one after the other.

use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SMALL: &str = "Grüße 😀\n";
const MIB: u64 = 1024 * 1024;
const LARGE_LEN: u64 = 64 * MIB;
/// 2020-01-01 00:00:00 UTC.
const OLD: u64 = 1_577_836_800;

struct Fixture {
    root: TempDir,
    source: PathBuf,
    large: PathBuf,
}

fn random_block(len: usize, mut seed: u64) -> Vec<u8> {
    let mut block = Vec::with_capacity(len);
    while block.len() < len {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        block.extend_from_slice(&seed.to_le_bytes());
    }
    block.truncate(len);
    block
}

fn write_large(path: &Path, blocks: usize) {
    let block = random_block(128 * 1024, 0x9E37_79B9_7F4A_7C15);
    let mut file = File::create(path).unwrap();
    for _ in 0..blocks {
        file.write_all(&block).unwrap();
    }
}

/// `source/large.pak` (64 MiB, last written 2020), `source/nested/empty/`, 2000 small files in `source/nested/`.
fn fixture() -> Fixture {
    let root = tempfile::Builder::new().prefix("TrebuchetCopyChecks-").tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir_all(source.join("nested").join("empty")).unwrap();
    let large = source.join("large.pak");
    write_large(&large, 512);
    OpenOptions::new().write(true).open(&large).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(OLD)).unwrap();
    for i in 0..2000 {
        fs::write(source.join("nested").join(format!("config-{i}.ini")), SMALL).unwrap();
    }
    Fixture { root, source, large }
}

/// `multi-source` with four copies of the large file.
fn multi_source(fixture: &Fixture) -> PathBuf {
    let multi = fixture.root.path().join("multi-source");
    fs::create_dir_all(&multi).unwrap();
    for i in 0..4 {
        fs::copy(&fixture.large, multi.join(format!("large-{i}.pak"))).unwrap();
    }
    multi
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for entry in entries(folder, None, None) {
        let entry = entry.unwrap();
        if !entry.is_dir {
            result.push(entry.path);
        }
    }
    result
}

fn temporaries_below(folder: &Path) -> usize {
    if !folder.exists() {
        return 0;
    }
    files_below(folder).iter().filter(|p| p.to_string_lossy().ends_with(".copying")).count()
}

fn copying_in(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .map(|listing| {
            listing
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".copying"))
                .collect()
        })
        .unwrap_or_default()
}

fn recorder() -> (Arc<Mutex<Vec<f64>>>, CopyOptions) {
    let reports = Arc::new(Mutex::new(Vec::new()));
    let sink = reports.clone();
    (reports, CopyOptions::with_progress(move |p| sink.lock().unwrap().push(p)))
}

fn same_contents(a: &Path, b: &Path) -> bool {
    fs::read(a).unwrap() == fs::read(b).unwrap()
}

fn is_monotonic(values: &[f64]) -> bool {
    values.windows(2).all(|w| w[0] <= w[1])
}

#[tokio::test]
async fn copies_contents_timestamps_and_empty_folders_with_throttled_progress() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let target = fixture.root.path().join("target");
    let (reports, options) = recorder();

    let started = Instant::now();
    let copy = tokio::spawn(copy_directory(fixture.source.clone(), target.clone(), CancellationToken::new(), options));
    let returned_after = started.elapsed();
    copy.await.unwrap().unwrap();
    let elapsed = started.elapsed();

    assert!(returned_after < Duration::from_millis(500), "copy returns promptly without enumerating on the caller");
    assert!(
        elapsed.as_secs_f64() >= (56 * MIB) as f64 / BYTES_PER_SECOND as f64,
        "large-file writes respect the 300 MB/s budget with a bounded burst ({elapsed:?})"
    );
    let copied_large = target.join("large.pak");
    assert!(same_contents(&fixture.large, &copied_large), "large file copied without corruption");
    assert_eq!(
        fs::metadata(&copied_large).unwrap().modified().unwrap(),
        UNIX_EPOCH + Duration::from_secs(OLD),
        "copy preserves last-write timestamps"
    );
    assert!(target.join("nested").join("empty").is_dir(), "empty directories survive migration");
    assert_eq!(files_below(&target).len(), 2001, "all small files copied");
    assert_eq!(fs::read_to_string(target.join("nested").join("config-1999.ini")).unwrap(), SMALL, "unicode preserved");
    let values = reports.lock().unwrap().clone();
    assert!(values.len() > 1 && *values.last().unwrap() == 1.0 && is_monotonic(&values), "progress: {values:?}");
    assert!(values[..values.len() - 1].iter().all(|&v| v < 1.0), "1 only at the end");
    assert!(
        values.len() as f64 <= elapsed.as_secs_f64() * 11.0 + 2.0,
        "progress reporting is throttled instead of flooding the UI ({} reports in {elapsed:?})",
        values.len()
    );
}

#[tokio::test]
async fn the_budget_is_shared_and_files_copy_in_parallel() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let multi = multi_source(&fixture);
    let target = fixture.root.path().join("multi-target");
    let max_active = Arc::new(AtomicUsize::new(0));
    let reports = Arc::new(Mutex::new(Vec::new()));
    let (active, sink, folder) = (max_active.clone(), reports.clone(), target.clone());
    let options = CopyOptions::with_progress(move |p| {
        active.fetch_max(copying_in(&folder).len(), Ordering::SeqCst);
        sink.lock().unwrap().push(p);
    });

    let started = Instant::now();
    copy_directory(&multi, &target, CancellationToken::new(), options).await.unwrap();
    let elapsed = started.elapsed();

    let max_active = max_active.load(Ordering::SeqCst);
    assert!(max_active > 1 && max_active <= MAX_CONCURRENT_FILES, "files copy concurrently: {max_active}");
    assert!(
        elapsed.as_secs_f64() >= (248 * MIB) as f64 / BYTES_PER_SECOND as f64,
        "the 300 MB/s budget is shared by all files, not multiplied per worker ({elapsed:?})"
    );
    for i in 0..4 {
        assert!(same_contents(&fixture.large, &target.join(format!("large-{i}.pak"))), "independent, correct contents");
    }
    let values = reports.lock().unwrap().clone();
    assert!(is_monotonic(&values) && *values.last().unwrap() == 1.0, "parallel progress stays monotonic: {values:?}");
}

#[tokio::test]
async fn workers_ramp_up_to_eight_and_drain_back_to_four_under_load() {
    let _serial = SERIAL.lock().await;
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("adaptive-source");
    let target = root.path().join("adaptive-target");
    fs::create_dir_all(&source).unwrap();
    // 24 files: after the eight started at the peak, four rounds remain to sample the drained workers.
    for i in 0..24 {
        write_large(&source.join(format!("file-{i}.pak")), 128);
    }
    let peak = Arc::new(AtomicUsize::new(0));
    let after_pressure = Arc::new(Mutex::new(Vec::new()));
    let first_wave: Arc<Mutex<Option<HashSet<String>>>> = Arc::new(Mutex::new(None));
    let quiet = CopyLoad { cpu: Some(0.20), memory: Some(0.40), available_memory: 4 * 1024 * MIB };
    let busy = CopyLoad { cpu: Some(0.95), ..quiet };

    let (peak_seen, after, wave, folder) = (peak.clone(), after_pressure.clone(), first_wave.clone(), target.clone());
    let progress = move |p: f64| {
        let copying = copying_in(&folder);
        peak_seen.fetch_max(copying.len(), Ordering::SeqCst);
        // The files in flight at the peak may finish; once they are all done the parked workers must not have taken
        // new ones. This is independent of disk speed and report timing.
        let mut wave = wave.lock().unwrap();
        match &*wave {
            None if copying.len() >= 8 => {
                *wave = Some(copying.iter().map(|t| target_of(t)).collect());
            }
            Some(first) if p < 1.0 && first.iter().all(|name| folder.join(name).exists()) => {
                after.lock().unwrap().push(copying.len());
            }
            _ => {}
        }
    };
    let peak_load = peak.clone();
    let options = CopyOptions {
        progress: Some(Arc::new(progress)),
        load: Some(Box::new(move || if peak_load.load(Ordering::SeqCst) >= 8 { busy } else { quiet })),
        sample_interval: Some(Duration::from_millis(10)),
        ..CopyOptions::default()
    };
    copy_directory(&source, &target, CancellationToken::new(), options).await.unwrap();

    assert_eq!(peak.load(Ordering::SeqCst), 8, "real copy workers ramp up to eight when the probe reports headroom");
    let after = after_pressure.lock().unwrap().clone();
    assert!(!after.is_empty() && after.iter().all(|&n| n <= 4), "workers drain back to four under pressure: {after:?}");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 24, "changing limits neither drops nor duplicates files");
}

/// `file-3.pak.<guid>.copying` → `file-3.pak`.
fn target_of(temporary: &str) -> String {
    let without_extension = |s: &str| s.rsplit_once('.').map_or(s.to_string(), |(stem, _)| stem.to_string());
    without_extension(&without_extension(temporary))
}

#[tokio::test]
async fn parallel_cancellation_removes_every_partial_file() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let multi = multi_source(&fixture);
    let target = fixture.root.path().join("parallel-cancel");
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let options = CopyOptions::with_progress(move |p| {
        if p > 0.0 {
            trigger.cancel();
        }
    });
    let result = copy_directory(&multi, &target, cancel, options).await;
    assert!(matches!(result, Err(CopyError::Cancelled)), "{result:?}");
    assert_eq!(temporaries_below(&target), 0, "cancellation awaits every worker's partial-file cleanup");
    assert_eq!(fs::read_dir(&multi).unwrap().count(), 4, "parallel cancellation preserves every original file");
}

#[tokio::test]
async fn one_failed_worker_stops_its_peers_and_reports_the_io_error() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let multi = multi_source(&fixture);
    let target = fixture.root.path().join("parallel-failure");
    #[cfg(unix)]
    std::os::unix::fs::symlink(fixture.root.path().join("missing-target"), multi.join("broken.pak")).unwrap();
    #[cfg(windows)]
    let _locked = {
        use std::os::windows::fs::OpenOptionsExt;
        OpenOptions::new().read(true).share_mode(0).open(multi.join("large-0.pak")).unwrap()
    };
    let copy = copy_directory(&multi, &target, CancellationToken::new(), CopyOptions::default());
    let result = tokio::time::timeout(Duration::from_secs(5), copy).await.expect("peers stop within 5 s");
    assert!(matches!(result, Err(CopyError::Io(_))), "the original I/O error, not a cancellation: {result:?}");
    assert_eq!(temporaries_below(&target), 0, "the failure cleans up every partial file");
}

#[tokio::test]
async fn cancellation_keeps_existing_destination_files_and_the_source() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let target = fixture.root.path().join("cancel-target");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("large.pak"), "keep existing destination").unwrap();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let options = CopyOptions::with_progress(move |p| {
        if p > 0.0 {
            trigger.cancel();
        }
    });
    let result = copy_directory(&fixture.source, &target, cancel, options).await;
    assert!(matches!(result, Err(CopyError::Cancelled)), "cancellation interrupts an individual large file");
    assert_eq!(fs::read_to_string(target.join("large.pak")).unwrap(), "keep existing destination");
    assert_eq!(temporaries_below(&target), 0, "cancellation removes temporary partial files");
    assert_eq!(fs::metadata(&fixture.large).unwrap().len(), LARGE_LEN, "cancellation never alters the original");
}

#[tokio::test]
async fn pre_cancelled_and_overlapping_copies_write_nothing() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let path = fixture.root.path().join("pre-cancelled");
    let result = copy_directory(&fixture.source, &path, cancel.clone(), CopyOptions::default()).await;
    assert!(matches!(result, Err(CopyError::Cancelled)));
    assert!(!path.exists(), "pre-cancelled operations create no destination");
    assert!(matches!(
        copy_directory_blocking(&fixture.source, &path, &cancel, CopyOptions::default()),
        Err(CopyError::Cancelled)
    ));
    assert!(!path.exists());

    let child = fixture.source.join("child");
    for bad in [fixture.source.clone(), child.clone(), fixture.root.path().to_path_buf()] {
        let result = copy_directory(&fixture.source, &bad, CancellationToken::new(), CopyOptions::default()).await;
        assert!(matches!(result, Err(CopyError::Overlap)), "overlap rejected before writing: {bad:?}");
    }
    assert!(!child.exists());
}

#[tokio::test]
async fn concurrent_copies_queue_and_a_cancelled_job_releases_the_gate() {
    let _serial = SERIAL.lock().await;
    let fixture = fixture();
    let cancel = CancellationToken::new();
    let first_progress = Arc::new(tokio::sync::Notify::new());
    let released = Arc::new((Mutex::new(false), Condvar::new()));
    let notified = Arc::new(AtomicBool::new(false));
    let (notify, release, once) = (first_progress.clone(), released.clone(), notified.clone());
    let options = CopyOptions::with_progress(move |p| {
        if p > 0.0 && p < 1.0 && !once.swap(true, Ordering::SeqCst) {
            notify.notify_one();
            let (lock, condvar) = &*release;
            let guard = lock.lock().unwrap();
            let _ = condvar.wait_timeout_while(guard, Duration::from_secs(5), |released| !*released).unwrap();
        }
    });
    let first = tokio::spawn(copy_directory(
        fixture.source.clone(),
        fixture.root.path().join("serialized-first"),
        cancel.clone(),
        options,
    ));
    tokio::time::timeout(Duration::from_secs(5), first_progress.notified()).await.expect("the first copy reports");

    let queued = CancellationToken::new();
    let timer = queued.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        timer.cancel();
    });
    let second_target = fixture.root.path().join("serialized-second");
    let second = copy_directory(&fixture.source, &second_target, queued, CopyOptions::default()).await;
    assert!(matches!(second, Err(CopyError::Cancelled)), "{second:?}");
    assert!(!second_target.exists(), "concurrent copies queue without extra disk scans or writes");

    cancel.cancel();
    {
        let (lock, condvar) = &*released;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    let first = first.await.unwrap();
    assert!(matches!(first, Err(CopyError::Cancelled)), "the active copy cancels and releases the gate: {first:?}");

    let empty = fixture.root.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let (reports, options) = recorder();
    copy_directory(&empty, fixture.root.path().join("empty-copy"), CancellationToken::new(), options).await.unwrap();
    assert_eq!(*reports.lock().unwrap(), [1.0], "an empty copy completes and the gate remains usable");
}

#[test]
fn sizes_and_copies_never_follow_links() {
    let _serial = SERIAL.blocking_lock();
    let fixture = fixture();
    let expected = LARGE_LEN + 2000 * SMALL.len() as u64;
    let lonely = fixture.root.path().join("loop-free");
    let loop_link = fixture.source.join("nested").join("loop");
    crate::links::make_directory_link(&loop_link, &fixture.source).unwrap();
    assert_eq!(directory_size(&fixture.source).unwrap(), expected, "profile sizing skips recursive links");
    assert_eq!(measure(&fixture.source, None, None).unwrap(), (2001, expected));

    copy_directory_blocking(&fixture.source, &lonely, &CancellationToken::new(), CopyOptions::default()).unwrap();
    assert_eq!(files_below(&lonely).len(), 2001);
    assert!(fs::symlink_metadata(lonely.join("nested").join("loop")).is_err(), "links are not copied");
    crate::links::remove_link(&loop_link).unwrap();
}

#[test]
fn skipped_folders_are_left_out() {
    let _serial = SERIAL.blocking_lock();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("Saved");
    fs::create_dir_all(source.join("ExtractedMods").join("deep")).unwrap();
    fs::create_dir_all(source.join("Config")).unwrap();
    fs::write(source.join("ExtractedMods").join("deep").join("mod.pak"), "big").unwrap();
    fs::write(source.join("Config").join("Game.ini"), "[x]").unwrap();
    let skip: SkipFn = Arc::new(|dir: &Path| dir.file_name().is_some_and(|n| n == "ExtractedMods"));
    assert_eq!(measure(&source, None, Some(&*skip)).unwrap(), (1, 3));
    let target = root.path().join("copy");
    let options = CopyOptions { skip: Some(skip), ..CopyOptions::default() };
    copy_directory_blocking(&source, &target, &CancellationToken::new(), options).unwrap();
    assert!(target.join("Config").join("Game.ini").is_file());
    assert!(!target.join("ExtractedMods").exists());
}

#[test]
fn a_linked_destination_is_never_written_through() {
    let _serial = SERIAL.blocking_lock();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir_all(source.join("Config")).unwrap();
    fs::write(source.join("Config").join("Game.ini"), "new").unwrap();
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let target = root.path().join("target");
    fs::create_dir_all(&target).unwrap();
    crate::links::make_directory_link(&target.join("Config"), &elsewhere).unwrap();
    let result = copy_directory_blocking(&source, &target, &CancellationToken::new(), CopyOptions::default());
    assert!(matches!(result, Err(CopyError::LinkedDestination(ref p)) if p.ends_with("Config")), "{result:?}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    crate::links::remove_link(&target.join("Config")).unwrap();
}

#[test]
fn a_linked_destination_folder_itself_is_refused() {
    let _serial = SERIAL.blocking_lock();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("Game.ini"), "new").unwrap();
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let target = root.path().join("target");
    crate::links::make_directory_link(&target, &elsewhere).unwrap();
    let result = copy_directory_blocking(&source, &target, &CancellationToken::new(), CopyOptions::default());
    assert!(matches!(result, Err(CopyError::LinkedDestination(ref p)) if p.ends_with("target")), "{result:?}");
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    crate::links::remove_link(&target).unwrap();
}

#[test]
fn two_thousand_small_files_are_copied() {
    let _serial = SERIAL.blocking_lock();
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("many");
    fs::create_dir_all(&source).unwrap();
    for i in 0..2000 {
        fs::write(source.join(format!("f{i}.txt")), format!("{i}")).unwrap();
    }
    let target = root.path().join("many-copy");
    let started = SystemTime::now();
    copy_directory_blocking(&source, &target, &CancellationToken::new(), CopyOptions::default()).unwrap();
    assert_eq!(fs::read_dir(&target).unwrap().count(), 2000);
    assert_eq!(fs::read_to_string(target.join("f1234.txt")).unwrap(), "1234");
    assert!(started.elapsed().unwrap() < Duration::from_secs(60));
}
