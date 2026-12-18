//! Server instances: instance 0 is downloaded from Steam, the others are copies of it (port of
//! `Steam.GetInstalledInstances`, `GetInstanceBuildId`, `SetInstanceBuildId`, `IsInstanceCopyCurrent`,
//! `UpdateServerFromInstance0`, `InvalidateInstanceCopies`, `RemoveAllSymbolicLinks` and the instance paths of
//! `AppSetup`).
//!
//! ```text
//! <data directory>/<Live|Enhanced|EnhancedPTC>/ServerInstances/Instance_<n>/
//!   buildid                                   build of the installed server (a plain number)
//!   trebuchet-copy-incomplete                 present while a copy from instance 0 runs (or broke)
//!   ConanSandbox/Binaries/Win64/ConanSandboxServer-Win64-Shipping.exe
//!   ConanSandbox/Saved                        junction to the server save, removed before every copy
//! ```

use async_trait::async_trait;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::{
    FILE_BUILD_ID, FILE_SERVER_BIN, FOLDER_GAME_BINARIES, FOLDER_GAME_SAVE, FOLDER_INSTANCE_PATTERN,
    FOLDER_SERVER_INSTANCES,
};

/// Marker of an unfinished copy (`Steam.CopyMarkerFile`).
pub const COPY_MARKER_FILE: &str = "trebuchet-copy-incomplete";

/// File operations that belong to the OS layer: links (junctions on Windows) and the copy engine.
#[async_trait]
pub trait InstanceFs: Send + Sync {
    /// True only for a junction on Windows or a symlink on Unix.
    fn is_directory_link(&self, path: &Path) -> io::Result<bool>;

    /// Removes only a directory link. A missing path is fine.
    fn remove_link(&self, path: &Path) -> io::Result<()>;

    /// Copies the content of `from` into `to`, without following junctions (`Tools.DeepCopyAsync`).
    /// Stops with an error when `cancel` fires.
    async fn deep_copy(&self, from: &Path, to: &Path, cancel: &CancellationToken) -> io::Result<()>;
}

/// Errors of the instance copy (`UpdateServerFromInstance0` throws them).
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("Can't update instance 0 with itself.")]
    SelfCopy,
    #[error("{} was not found.", .0.display())]
    Instance0Missing(PathBuf),

    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Joins a path of `Constants` written with `\` (`ConanSandbox\Binaries\Win64`) component by component.
pub fn join_relative(base: &Path, relative: &str) -> PathBuf {
    relative.split(['\\', '/']).filter(|p| !p.is_empty()).fold(base.to_path_buf(), |path, part| path.join(part))
}

/// Folders of the server instances of one edition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePaths {
    data_dir: PathBuf,
    edition: GameEdition,
}

impl InstancePaths {
    /// `data_dir` is the directory of the downloaded data (`AppSetup.GetCommonAppDataDirectory`).
    pub fn new(data_dir: impl Into<PathBuf>, edition: GameEdition) -> Self {
        Self { data_dir: data_dir.into(), edition }
    }

    /// Edition whose version folder holds the instances (`AppSetup.VersionFolder`).
    pub fn edition(&self) -> GameEdition {
        self.edition
    }

    /// `<data>/<VersionFolder>/ServerInstances` (`AppSetup.GetBaseInstancePath`).
    pub fn base(&self) -> PathBuf {
        self.data_dir.join(self.edition.version_folder()).join(FOLDER_SERVER_INSTANCES)
    }

    /// `.../ServerInstances/Instance_<n>` (`AppSetup.GetInstancePath`).
    pub fn instance(&self, instance: usize) -> PathBuf {
        self.base().join(FOLDER_INSTANCE_PATTERN.replace("{0}", &instance.to_string()))
    }

    /// The shipping binary of an instance (`AppSetup.GetInstanceInternalBinary`).
    pub fn server_binary(&self, instance: usize) -> PathBuf {
        server_binary_in(&self.instance(instance))
    }

    /// `ConanSandbox/Saved` of an instance (the junction to the server save).
    pub fn saved(&self, instance: usize) -> PathBuf {
        join_relative(&self.instance(instance), FOLDER_GAME_SAVE)
    }

    /// `buildid` of an instance (`Constants.FileBuildID`).
    pub fn build_id_file(&self, instance: usize) -> PathBuf {
        self.instance(instance).join(FILE_BUILD_ID)
    }
}

fn server_binary_in(instance_dir: &Path) -> PathBuf {
    join_relative(instance_dir, FOLDER_GAME_BINARIES).join(FILE_SERVER_BIN)
}

/// The instances of one edition, with the OS layer for links and copies.
pub struct ServerInstances {
    paths: InstancePaths,
    fs: std::sync::Arc<dyn InstanceFs>,
}

impl std::fmt::Debug for ServerInstances {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerInstances").field("paths", &self.paths).finish_non_exhaustive()
    }
}

impl ServerInstances {
    /// Instances below `paths`, links and copies through `fs`.
    pub fn new(paths: InstancePaths, fs: std::sync::Arc<dyn InstanceFs>) -> Self {
        Self { paths, fs }
    }

    /// Folders of the instances.
    pub fn paths(&self) -> &InstancePaths {
        &self.paths
    }

    /// Instance folders that contain the server binary (`Steam.GetInstalledInstances`). The files are not checked.
    pub fn installed_instances(&self) -> usize {
        let Ok(entries) = std::fs::read_dir(self.paths.base()) else {
            return 0;
        };
        entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter(|e| server_binary_in(&e.path()).is_file())
            .count()
    }

    /// Installed build of an instance, 0 when unknown (`Steam.GetInstanceBuildId`).
    pub fn instance_build_id(&self, instance: usize) -> u64 {
        std::fs::read_to_string(self.paths.build_id_file(instance)).ok().and_then(|text| text.parse().ok()).unwrap_or(0)
    }

    /// Writes the build of an instance (`Steam.SetInstanceBuildId`).
    pub fn set_instance_build_id(&self, instance: usize, build_id: u64) -> io::Result<()> {
        std::fs::write(self.paths.build_id_file(instance), build_id.to_string())
    }

    /// The instance is installed, its copy finished and it has the build of instance 0 (`Steam.IsInstanceCopyCurrent`).
    pub fn is_instance_copy_current(&self, instance: usize) -> bool {
        let path = self.paths.instance(instance);
        let build = self.instance_build_id(instance);
        self.paths.server_binary(instance).is_file()
            && !path.join(COPY_MARKER_FILE).exists()
            && build != 0
            && build == self.instance_build_id(0)
    }

    /// Makes the next server update copy instance 0 to every other instance again ("Verify files",
    /// `Steam.InvalidateInstanceCopies`): deletes the build file of instances 1..count.
    pub fn invalidate_instance_copies(&self, count: usize) {
        for instance in 1..count {
            let file = self.paths.build_id_file(instance);
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => warn!("Could not reset the build id of instance {instance}: {e}"),
            }
        }
    }

    /// Removes the `Saved` junction of every instance folder (`Steam.RemoveAllSymbolicLinks`), so a copy never
    /// copies a server save.
    pub fn remove_all_symbolic_links(&self) -> io::Result<()> {
        let Ok(entries) = std::fs::read_dir(self.paths.base()) else {
            return Ok(());
        };
        for entry in entries.filter_map(Result::ok).filter(|e| e.path().is_dir()) {
            self.fs.remove_link(&join_relative(&entry.path(), FOLDER_GAME_SAVE))?;
        }
        Ok(())
    }

    /// Replaces an instance by a copy of instance 0 (`Steam.UpdateServerFromInstance0`): removes both `Saved`
    /// junctions, deletes the instance, writes the marker, copies, deletes the marker. The marker stays when the copy
    /// does not finish, so a half copied instance never counts as current.
    pub async fn update_from_instance0(
        &self,
        instance: usize,
        cancel: &CancellationToken,
    ) -> Result<(), InstanceError> {
        if instance == 0 {
            return Err(InstanceError::SelfCopy);
        }
        info!("Updating server instance {instance} from instance 0.");
        let target = self.paths.instance(instance);
        let source = self.paths.instance(0);
        if !source.is_dir() {
            return Err(InstanceError::Instance0Missing(source));
        }
        // Deleting a whole server (many thousand files) blocks: not on a runtime thread.
        let (fs, saved0, saved) = (self.fs.clone(), self.paths.saved(0), self.paths.saved(instance));
        let folder = target.clone();
        tokio::task::spawn_blocking(move || -> Result<(), InstanceError> {
            // A real Saved folder (a server started without Trebuchet) holds a world: it is moved beside the instance
            // folders instead of being deleted with the link (C# deleted it), and the copy goes on.
            for path in [&saved0, &saved] {
                match std::fs::symlink_metadata(path) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                    Ok(_) if !fs.is_directory_link(path)? => {
                        let kept = kept_saved_path(path, std::time::SystemTime::now());
                        std::fs::rename(path, &kept)?;
                        tracing::warn!(
                            "{} was a real folder, not a link to a save: moved to {}",
                            path.display(),
                            kept.display()
                        );
                    }
                    Ok(_) => {}
                }
            }
            fs.remove_link(&saved0)?;
            fs.remove_link(&saved)?;
            match std::fs::remove_dir_all(&folder) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            std::fs::create_dir_all(&folder)?;
            Ok(())
        })
        .await
        .map_err(io::Error::other)??;

        if cancel.is_cancelled() {
            return Err(InstanceError::Cancelled);
        }
        let marker = target.join(COPY_MARKER_FILE);
        std::fs::write(&marker, iso8601_utc(SystemTime::now()))?;
        if let Err(e) = self.fs.deep_copy(&source, &target, cancel).await {
            return Err(if cancel.is_cancelled() { InstanceError::Cancelled } else { e.into() });
        }
        if cancel.is_cancelled() {
            return Err(InstanceError::Cancelled);
        }
        std::fs::remove_file(&marker)?;
        Ok(())
    }
}

/// `DateTime.UtcNow.ToString("O")`: `2026-11-30T14:05:09.1234567Z`.
pub fn iso8601_utc(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:07}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
        since.subsec_nanos() / 100
    )
}

/// Where a real Saved folder of an instance is kept: beside the instance folder (which the copy replaces), named
/// after the instance and the time (Unix seconds).
fn kept_saved_path(saved: &Path, at: std::time::SystemTime) -> PathBuf {
    let stamp = at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // <instance>/ConanSandbox/Saved → <instances>/<instance>.Saved-<time>
    let instance = saved.parent().and_then(Path::parent).unwrap_or(saved);
    let name = instance.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Instance".into());
    instance.with_file_name(format!("{name}.Saved-{stamp}"))
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Plain copy without links; records what it was asked to do.
    #[derive(Default)]
    pub(crate) struct FakeFs {
        pub removed_links: Mutex<Vec<PathBuf>>,
        /// Threads the links were removed on.
        pub remove_threads: Mutex<Vec<std::thread::ThreadId>>,
        pub copies: Mutex<Vec<(PathBuf, PathBuf)>>,
        pub fail_copy: std::sync::atomic::AtomicBool,
    }

    fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_dir(&entry.path(), &target)?;
            } else {
                fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }

    #[async_trait]
    impl InstanceFs for FakeFs {
        fn is_directory_link(&self, path: &Path) -> io::Result<bool> {
            Ok(path.is_symlink())
        }

        fn remove_link(&self, path: &Path) -> io::Result<()> {
            self.removed_links.lock().unwrap().push(path.to_path_buf());
            self.remove_threads.lock().unwrap().push(std::thread::current().id());
            if path.is_symlink() {
                fs::remove_file(path)?;
            }
            Ok(())
        }

        async fn deep_copy(&self, from: &Path, to: &Path, cancel: &CancellationToken) -> io::Result<()> {
            self.copies.lock().unwrap().push((from.to_path_buf(), to.to_path_buf()));
            if self.fail_copy.load(std::sync::atomic::Ordering::SeqCst) || cancel.is_cancelled() {
                return Err(io::Error::other("copy failed"));
            }
            copy_dir(from, to)
        }
    }

    /// Puts a server binary and a build file into an instance.
    pub(crate) fn install(paths: &InstancePaths, instance: usize, build: Option<u64>) {
        let bin = paths.server_binary(instance);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, b"exe").unwrap();
        if let Some(build) = build {
            fs::write(paths.build_id_file(instance), build.to_string()).unwrap();
        }
    }

    fn setup() -> (tempfile::TempDir, Arc<FakeFs>, ServerInstances) {
        let dir = tempfile::tempdir().unwrap();
        let fs = Arc::new(FakeFs::default());
        let instances = ServerInstances::new(InstancePaths::new(dir.path(), GameEdition::Enhanced), fs.clone());
        (dir, fs, instances)
    }

    #[test]
    fn paths_like_appsetup() {
        let paths = InstancePaths::new("/data", GameEdition::Enhanced);
        assert_eq!(paths.instance(2), PathBuf::from("/data/Enhanced/ServerInstances/Instance_2"));
        assert_eq!(
            paths.server_binary(0),
            PathBuf::from(
                "/data/Enhanced/ServerInstances/Instance_0/ConanSandbox/Binaries/Win64/ConanSandboxServer-Win64-Shipping.exe"
            )
        );
        assert_eq!(paths.saved(1), PathBuf::from("/data/Enhanced/ServerInstances/Instance_1/ConanSandbox/Saved"));
        assert_eq!(
            InstancePaths::new("/data", GameEdition::Legacy).build_id_file(0),
            PathBuf::from("/data/Live/ServerInstances/Instance_0/buildid")
        );
    }

    #[test]
    fn build_ids_and_installed_count() {
        let (_dir, _fs, instances) = setup();
        assert_eq!(instances.installed_instances(), 0);
        assert_eq!(instances.instance_build_id(0), 0);
        install(instances.paths(), 0, Some(100));
        install(instances.paths(), 1, None);
        fs::create_dir_all(instances.paths().instance(2)).unwrap();
        assert_eq!(instances.installed_instances(), 2);
        assert_eq!(instances.instance_build_id(0), 100);
        fs::write(instances.paths().build_id_file(1), "garbage").unwrap();
        assert_eq!(instances.instance_build_id(1), 0);
        instances.set_instance_build_id(1, 101).unwrap();
        assert_eq!(fs::read_to_string(instances.paths().build_id_file(1)).unwrap(), "101");
    }

    #[test]
    fn copy_is_current_only_with_binary_same_build_and_no_marker() {
        let (_dir, _fs, instances) = setup();
        install(instances.paths(), 0, Some(100));
        assert!(!instances.is_instance_copy_current(1), "missing");
        install(instances.paths(), 1, Some(99));
        assert!(!instances.is_instance_copy_current(1), "other build");
        instances.set_instance_build_id(1, 100).unwrap();
        assert!(instances.is_instance_copy_current(1));
        fs::write(instances.paths().instance(1).join(COPY_MARKER_FILE), "x").unwrap();
        assert!(!instances.is_instance_copy_current(1), "unfinished copy");
        fs::remove_file(instances.paths().instance(1).join(COPY_MARKER_FILE)).unwrap();
        fs::remove_file(instances.paths().server_binary(1)).unwrap();
        assert!(!instances.is_instance_copy_current(1), "binary missing");

        install(instances.paths(), 1, Some(100));
        install(instances.paths(), 2, Some(100));
        instances.invalidate_instance_copies(3);
        assert!(!instances.is_instance_copy_current(1));
        assert!(!instances.is_instance_copy_current(2));
        assert_eq!(instances.instance_build_id(0), 100, "instance 0 keeps its build");
    }

    // C# deleted a real Saved folder with the link; refusing the copy instead would leave the server without updates.
    #[tokio::test]
    async fn a_real_saved_folder_is_moved_beside_the_instances_and_the_copy_goes_on() {
        for instance in [0, 1] {
            let (_dir, _fs_layer, instances) = setup();
            let paths = instances.paths();
            install(paths, 0, Some(100));
            install(paths, 1, Some(50));
            let saved = paths.saved(instance);
            fs::create_dir_all(&saved).unwrap();
            fs::write(saved.join("game.db"), b"keep").unwrap();

            instances.update_from_instance0(1, &CancellationToken::new()).await.unwrap();
            let root = paths.instance(instance).parent().unwrap().to_path_buf();
            let kept: Vec<_> = fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.file_name().unwrap().to_string_lossy().contains(".Saved-"))
                .collect();
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!(fs::read(kept[0].join("game.db")).unwrap(), b"keep", "the world is kept");
        }
    }

    #[test]
    fn a_kept_saved_folder_is_named_after_its_instance_and_time() {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_797_000_000);
        let saved = Path::new("data").join("Instance_1").join("ConanSandbox").join("Saved");
        assert_eq!(kept_saved_path(&saved, at), Path::new("data").join("Instance_1.Saved-1797000000"));
    }

    #[tokio::test]
    async fn copy_from_instance0() {
        let (_dir, fs_layer, instances) = setup();
        let paths = instances.paths().clone();
        let cancel = CancellationToken::new();
        assert!(matches!(instances.update_from_instance0(0, &cancel).await, Err(InstanceError::SelfCopy)));
        assert!(matches!(instances.update_from_instance0(1, &cancel).await, Err(InstanceError::Instance0Missing(_))));

        install(&paths, 0, Some(100));
        install(&paths, 1, Some(50));
        fs::write(paths.instance(1).join("stale.txt"), b"old").unwrap();
        instances.update_from_instance0(1, &cancel).await.unwrap();

        assert!(instances.is_instance_copy_current(1));
        assert!(!paths.instance(1).join("stale.txt").exists(), "the instance is replaced, not merged");
        assert!(!paths.instance(1).join(COPY_MARKER_FILE).exists());
        assert_eq!(*fs_layer.removed_links.lock().unwrap(), [paths.saved(0), paths.saved(1)]);
        assert_eq!(*fs_layer.copies.lock().unwrap(), [(paths.instance(0), paths.instance(1))]);

        fs_layer.fail_copy.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(matches!(instances.update_from_instance0(2, &cancel).await, Err(InstanceError::Io(_))));
        assert!(paths.instance(2).join(COPY_MARKER_FILE).exists(), "the marker stays");
        assert!(!instances.is_instance_copy_current(2));

        cancel.cancel();
        assert!(matches!(instances.update_from_instance0(2, &cancel).await, Err(InstanceError::Cancelled)));
    }

    #[tokio::test]
    async fn deleting_an_instance_does_not_block_the_runtime() {
        let (_dir, fs_layer, instances) = setup();
        install(instances.paths(), 0, Some(100));
        install(instances.paths(), 1, Some(50));
        instances.update_from_instance0(1, &CancellationToken::new()).await.unwrap();
        // The test runtime runs on this thread only.
        let here = std::thread::current().id();
        let threads = fs_layer.remove_threads.lock().unwrap();
        assert_eq!(threads.len(), 2);
        assert!(threads.iter().all(|thread| *thread != here), "links and the old instance go on the blocking pool");
    }

    #[test]
    fn removes_saved_links_of_every_instance() {
        let (_dir, fs_layer, instances) = setup();
        instances.remove_all_symbolic_links().unwrap();
        assert!(fs_layer.removed_links.lock().unwrap().is_empty());
        install(instances.paths(), 0, None);
        install(instances.paths(), 3, None);
        instances.remove_all_symbolic_links().unwrap();
        let mut removed = fs_layer.removed_links.lock().unwrap().clone();
        removed.sort();
        assert_eq!(removed, [instances.paths().saved(0), instances.paths().saved(3)]);
    }

    #[test]
    fn marker_time_format() {
        let t = UNIX_EPOCH + Duration::from_secs(1_764_511_509) + Duration::from_nanos(123_456_700);
        assert_eq!(iso8601_utc(t), "2025-11-30T14:05:09.1234567Z");
        assert_eq!(iso8601_utc(UNIX_EPOCH), "1970-01-01T00:00:00.0000000Z");
        assert_eq!(iso8601_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00.0000000Z");
    }
}
