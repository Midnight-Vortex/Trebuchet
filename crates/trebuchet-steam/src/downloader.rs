//! Runs the selected backend and, if allowed, the other one when it fails.

use crate::backend::{
    AppInstall, AppRequest, BackendError, BackendKind, BackendSettings, ContentBackend, JobContext, ProgressEvent,
    UgcInstall, WorkshopItem,
};
use crate::depotdownloader::DepotDownloaderBackend;
use crate::layout::WorkshopLayout;
use crate::session::SteamroomSession;
use crate::steamroom_backend::SteamroomBackend;
use std::collections::HashSet;
use std::sync::Arc;
use tracing::{info, warn};

/// Result for one workshop item.
#[derive(Debug)]
pub struct ItemOutcome {
    pub published_file_id: u64,
    /// The backend that installed the item and what it installed.
    pub result: Result<(BackendKind, UgcInstall), BackendError>,
}

/// Workshop items downloaded at the same time: the requests to Steam, unpacking and the check of the files on disk of
/// each run on their own task, so several cores share the work (the chunks of each item are fetched in parallel
/// anyway). The download slots of the settings are split between them.
pub const PARALLEL_ITEMS: usize = 4;

/// The selected backend with the other one as fallback (`ContentDownloader` of the DepotDownloader fork).
#[derive(Clone)]
pub struct ContentDownloader {
    primary: Arc<dyn ContentBackend>,
    secondary: Option<Arc<dyn ContentBackend>>,
    fallback: bool,
}

impl ContentDownloader {
    /// `primary` first; `secondary` after a failure (not a cancel) when `fallback` is on.
    pub fn new(primary: Arc<dyn ContentBackend>, secondary: Option<Arc<dyn ContentBackend>>, fallback: bool) -> Self {
        Self { primary, secondary, fallback }
    }

    /// steamroom and DepotDownloader in the order of the settings.
    pub fn from_settings(settings: &BackendSettings) -> Self {
        Self::from_settings_with_session(settings, Arc::new(SteamroomSession::new()))
    }

    /// Like [`ContentDownloader::from_settings`], with steamroom on a connection shared with the other Steam
    /// requests (the single `Steam3Session` of the C# version).
    pub fn from_settings_with_session(settings: &BackendSettings, session: Arc<SteamroomSession>) -> Self {
        let steamroom: Arc<dyn ContentBackend> = Arc::new(SteamroomBackend::with_session(session));
        let depot: Arc<dyn ContentBackend> =
            Arc::new(DepotDownloaderBackend::new(settings.depot_downloader_path.clone()));
        let (primary, secondary) = match settings.primary {
            BackendKind::Steamroom => (steamroom, depot),
            BackendKind::DepotDownloader => (depot, steamroom),
        };
        Self::new(primary, Some(secondary), settings.fallback)
    }

    /// The backend tried first.
    pub fn primary_kind(&self) -> BackendKind {
        self.primary.kind()
    }

    fn backends(&self) -> impl Iterator<Item = &Arc<dyn ContentBackend>> {
        std::iter::once(&self.primary).chain(self.secondary.iter().filter(|_| self.fallback))
    }

    /// Downloads one item, with the fallback.
    pub async fn download_workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &std::path::Path,
        ctx: &JobContext,
    ) -> Result<(BackendKind, UgcInstall), BackendError> {
        let mut last_error = None;
        for backend in self.backends() {
            if ctx.cancel.is_cancelled() {
                return Err(BackendError::Cancelled);
            }
            match backend.download_workshop_item(item, dir, ctx).await {
                Ok(install) => return Ok((backend.kind(), install)),
                Err(e) if !e.allows_fallback() => return Err(e),
                Err(e) => {
                    warn!("workshop item {}: {e}", item.published_file_id);
                    last_error = Some(e);
                }
            }
        }
        Err(last_error.unwrap_or(BackendError::Cancelled))
    }

    /// Installs or updates workshop items (`Steam.UpdateMods`) and records each installed manifest in
    /// `depot.config`. An item is marked as unfinished before its download starts, as DepotDownloader does,
    /// so an interrupted download shows as corrupted and is fetched again.
    pub async fn update_workshop_items(
        &self,
        layout: &WorkshopLayout,
        items: &[WorkshopItem],
        ctx: &JobContext,
    ) -> Vec<ItemOutcome> {
        self.update_workshop_items_with(layout, items, ctx, |_, ctx| ctx.clone()).await
    }

    /// [`ContentDownloader::update_workshop_items`] with a context per item, made by `item_ctx` from the shared one
    /// (progress per mod for the mod list rows).
    pub async fn update_workshop_items_with<F>(
        &self,
        layout: &WorkshopLayout,
        items: &[WorkshopItem],
        ctx: &JobContext,
        item_ctx: F,
    ) -> Vec<ItemOutcome>
    where
        F: Fn(&WorkshopItem, &JobContext) -> JobContext + Send + Sync,
    {
        let mut store = layout.load_store();
        let mut seen = HashSet::new();
        let queue: Vec<WorkshopItem> = items.iter().filter(|i| seen.insert(i.published_file_id)).copied().collect();
        let parallel = PARALLEL_ITEMS.min(ctx.max_downloads).min(queue.len()).max(1);
        // DepotDownloader (a process per item) gets its share of the slots; steamroom jobs share one limit of chunk
        // requests instead, so an item running alone (the last, big one) is not held to its share.
        let slots = (ctx.max_downloads / parallel).max(1);
        let chunk_limit = crate::backend::ChunkLimit::new(ctx.max_downloads);
        let mut results: Vec<Option<Result<(BackendKind, UgcInstall), BackendError>>> =
            queue.iter().map(|_| None).collect();
        let mut running = tokio::task::JoinSet::new();
        let mut tasks = std::collections::HashMap::new();
        let mut contexts = std::collections::HashMap::new();
        let mut next = 0;
        loop {
            while running.len() < parallel && next < queue.len() {
                let (index, item) = (next, queue[next]);
                next += 1;
                let id = item.published_file_id;
                if ctx.cancel.is_cancelled() {
                    results[index] = Some(Err(BackendError::Cancelled));
                    continue;
                }
                let dir = layout.item_dir(item.consumer_app_id, id);
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    results[index] = Some(Err(e.into()));
                    continue;
                }
                store.mark_ugc_started(id);
                save(&store);
                let mut item_ctx = item_ctx(&item, ctx);
                item_ctx.max_downloads = slots;
                item_ctx.chunk_limit = Some(chunk_limit.clone());
                contexts.insert(index, item_ctx.clone());
                let this = self.clone();
                let task = running.spawn(async move { this.download_workshop_item(&item, &dir, &item_ctx).await });
                tasks.insert(task.id(), index);
            }
            let Some(joined) = running.join_next_with_id().await else { break };
            let (index, result) = match joined {
                Ok((task, result)) => (tasks[&task], result),
                Err(e) => (tasks[&e.id()], Err(BackendError::failed(self.primary_kind(), e))),
            };
            let id = queue[index].published_file_id;
            let mut result = result;
            if let Ok((kind, install)) = &result {
                info!("workshop item {id} installed with {kind} (manifest {})", install.manifest_id);
                store.set_ugc_manifest(id, install.manifest_id);
                // Not recorded means not installed: the next check would still see the old version (or the mark of
                // the started download), so the mod is reported as failed with the reason.
                if let Err(e) = store.save() {
                    warn!("cannot save {}: {e}", store.path().display());
                    // Back to "started, not finished" in memory as well, so a later save (of the next mod) does
                    // not record this version after all: the mod shows as damaged and is fetched again.
                    store.mark_ugc_started(id);
                    let reason = format!("installed, but {} could not be saved: {e}", store.path().display());
                    result = Err(BackendError::failed(*kind, reason));
                }
            }
            // Only now is the outcome final (recorded, or failed after the fallback): the row stops showing it.
            if let Some(item_ctx) = contexts.remove(&index) {
                item_ctx.report(ProgressEvent::Ended { installed: result.is_ok() });
            }
            results[index] = Some(result);
        }
        queue
            .iter()
            .zip(results)
            .map(|(item, result)| ItemOutcome {
                published_file_id: item.published_file_id,
                result: result.unwrap_or(Err(BackendError::Cancelled)),
            })
            .collect()
    }

    /// Installs or updates an app (the dedicated server), with the fallback.
    pub async fn download_app(
        &self,
        request: &AppRequest,
        ctx: &JobContext,
    ) -> Result<(BackendKind, AppInstall), BackendError> {
        let mut last_error = None;
        for backend in self.backends() {
            if ctx.cancel.is_cancelled() {
                return Err(BackendError::Cancelled);
            }
            match backend.download_app(request, ctx).await {
                Ok(install) => return Ok((backend.kind(), install)),
                Err(e) if !e.allows_fallback() => return Err(e),
                Err(e) => {
                    warn!("app {}: {e}", request.app_id);
                    last_error = Some(e);
                }
            }
        }
        Err(last_error.unwrap_or(BackendError::Cancelled))
    }
}

fn save(store: &crate::depot_config::DepotConfigStore) {
    if let Err(e) = store.save() {
        warn!("cannot save {}: {e}", store.path().display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::depot_config::UgcStatus;
    use async_trait::async_trait;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio_util::sync::CancellationToken;

    struct Fake {
        kind: BackendKind,
        fail: Option<fn() -> BackendError>,
        calls: AtomicUsize,
    }

    impl Fake {
        fn ok(kind: BackendKind) -> Arc<Self> {
            Arc::new(Self { kind, fail: None, calls: AtomicUsize::new(0) })
        }
        fn failing(kind: BackendKind, fail: fn() -> BackendError) -> Arc<Self> {
            Arc::new(Self { kind, fail: Some(fail), calls: AtomicUsize::new(0) })
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl ContentBackend for Fake {
        fn kind(&self) -> BackendKind {
            self.kind
        }

        async fn download_workshop_item(
            &self,
            item: &WorkshopItem,
            dir: &Path,
            _ctx: &JobContext,
        ) -> Result<UgcInstall, BackendError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(fail) = self.fail {
                return Err(fail());
            }
            Ok(UgcInstall {
                published_file_id: item.published_file_id,
                consumer_app_id: item.consumer_app_id,
                manifest_id: item.manifest_id,
                dir: dir.to_path_buf(),
            })
        }

        async fn download_app(&self, _r: &AppRequest, _ctx: &JobContext) -> Result<AppInstall, BackendError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.fail {
                Some(fail) => Err(fail()),
                None => Ok(AppInstall::default()),
            }
        }
    }

    const ITEM: WorkshopItem = WorkshopItem { published_file_id: 77, consumer_app_id: 440_900, manifest_id: 1234 };

    fn ctx() -> JobContext {
        JobContext::new(CancellationToken::new())
    }

    fn broken() -> BackendError {
        BackendError::failed(BackendKind::Steamroom, "CDN refused")
    }

    #[tokio::test]
    async fn falls_back_to_secondary() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        let primary = Fake::failing(BackendKind::Steamroom, broken);
        let secondary = Fake::ok(BackendKind::DepotDownloader);
        let dl = ContentDownloader::new(primary.clone(), Some(secondary.clone()), true);

        let out = dl.update_workshop_items(&layout, &[ITEM, ITEM], &ctx()).await;
        assert_eq!(out.len(), 1, "duplicates are downloaded once");
        let (kind, install) = out[0].result.as_ref().unwrap();
        assert_eq!(*kind, BackendKind::DepotDownloader);
        assert_eq!(install.dir, layout.item_dir(440_900, 77));
        assert_eq!((primary.calls(), secondary.calls()), (1, 1));
        assert_eq!(layout.load_store().ugc_status(77, 1234), UgcStatus::UpToDate);
    }

    #[tokio::test]
    async fn a_mod_that_cannot_be_recorded_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        // A folder where depot.config belongs: the file cannot be written.
        std::fs::create_dir_all(layout.load_store().path()).unwrap();
        let dl = ContentDownloader::new(Fake::ok(BackendKind::Steamroom), None, false);
        let ended = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut ctx = ctx();
        let seen = ended.clone();
        ctx.progress = Some(Arc::new(move |event| {
            if let ProgressEvent::Ended { installed } = event {
                seen.lock().unwrap().push(installed);
            }
        }));
        let out = dl.update_workshop_items(&layout, &[ITEM], &ctx).await;
        let error = out[0].result.as_ref().unwrap_err().to_string();
        assert!(error.contains("could not be saved"), "{error}");
        assert_eq!(*ended.lock().unwrap(), vec![false]);
    }

    /// Installs every item; the second one also clears what blocked `depot.config` (a passing failure).
    struct Unblocking(std::path::PathBuf);

    #[async_trait]
    impl ContentBackend for Unblocking {
        fn kind(&self) -> BackendKind {
            BackendKind::Steamroom
        }

        async fn download_workshop_item(
            &self,
            item: &WorkshopItem,
            dir: &Path,
            _ctx: &JobContext,
        ) -> Result<UgcInstall, BackendError> {
            if item.published_file_id == 2 {
                std::fs::remove_dir_all(&self.0).unwrap();
            }
            Ok(UgcInstall {
                published_file_id: item.published_file_id,
                consumer_app_id: item.consumer_app_id,
                manifest_id: item.manifest_id,
                dir: dir.to_path_buf(),
            })
        }

        async fn download_app(&self, _r: &AppRequest, _ctx: &JobContext) -> Result<AppInstall, BackendError> {
            Ok(AppInstall::default())
        }
    }

    #[tokio::test]
    async fn a_failed_record_is_not_saved_later_with_the_next_mod() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        let blocker = layout.load_store().path().to_path_buf();
        std::fs::create_dir_all(&blocker).unwrap();
        let dl = ContentDownloader::new(Arc::new(Unblocking(blocker)), None, false);
        let mut ctx = ctx();
        // One after the other: the first is recorded while the file is blocked, the second after it is free.
        ctx.max_downloads = 1;
        let first = WorkshopItem { published_file_id: 1, ..ITEM };
        let second = WorkshopItem { published_file_id: 2, ..ITEM };
        let out = dl.update_workshop_items(&layout, &[first, second], &ctx).await;
        assert!(out[0].result.is_err());
        assert!(out[1].result.is_ok());
        let store = layout.load_store();
        // The first mod was not recorded as installed by the save of the second: it counts as damaged.
        assert_eq!(store.ugc_status(1, ITEM.manifest_id), UgcStatus::Corrupted);
        assert_eq!(store.ugc_status(2, ITEM.manifest_id), UgcStatus::UpToDate);
    }

    /// A backend that counts how many items run at the same time. With `gate`, the first [`PARALLEL_ITEMS`] items
    /// wait for each other, so the count never depends on how fast the machine is.
    struct Slow {
        active: AtomicUsize,
        peak: AtomicUsize,
        slots: std::sync::Mutex<Vec<usize>>,
        gate: std::sync::atomic::AtomicBool,
    }

    #[async_trait]
    impl ContentBackend for Slow {
        fn kind(&self) -> BackendKind {
            BackendKind::Steamroom
        }

        async fn download_workshop_item(
            &self,
            item: &WorkshopItem,
            dir: &Path,
            ctx: &JobContext,
        ) -> Result<UgcInstall, BackendError> {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            self.slots.lock().unwrap().push(ctx.max_downloads);
            if self.gate.load(Ordering::SeqCst) && item.published_file_id <= PARALLEL_ITEMS as u64 {
                let start = std::time::Instant::now();
                while self.peak.load(Ordering::SeqCst) < PARALLEL_ITEMS
                    && start.elapsed() < std::time::Duration::from_secs(10)
                {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            }
            // Later items finish first: the outcomes still come in the order of the list.
            tokio::time::sleep(std::time::Duration::from_millis(40 - item.published_file_id % 4 * 10)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            if item.published_file_id == 5 {
                return Err(BackendError::failed(BackendKind::Steamroom, "gone from the workshop"));
            }
            Ok(UgcInstall {
                published_file_id: item.published_file_id,
                consumer_app_id: item.consumer_app_id,
                manifest_id: item.manifest_id,
                dir: dir.to_path_buf(),
            })
        }

        async fn download_app(&self, _r: &AppRequest, _ctx: &JobContext) -> Result<AppInstall, BackendError> {
            Ok(AppInstall::default())
        }
    }

    // Several mods at the same time, each on its own task; the download slots of the settings are shared.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn workshop_items_download_side_by_side() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        let slow = Arc::new(Slow {
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            slots: Default::default(),
            gate: true.into(),
        });
        let dl = ContentDownloader::new(slow.clone(), None, false);
        let items: Vec<WorkshopItem> = (1..=7)
            .map(|id| WorkshopItem { published_file_id: id, consumer_app_id: 440_900, manifest_id: id * 10 })
            .collect();
        let mut context = ctx();
        context.max_downloads = 8;

        let out = dl.update_workshop_items(&layout, &items, &context).await;
        let ids: Vec<u64> = out.iter().map(|o| o.published_file_id).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6, 7], "in the order of the list");
        assert_eq!(slow.peak.load(Ordering::SeqCst), PARALLEL_ITEMS);
        assert!(slow.slots.lock().unwrap().iter().all(|&slots| slots == 8 / PARALLEL_ITEMS));
        let store = layout.load_store();
        for o in &out {
            let expected = if o.published_file_id == 5 { UgcStatus::Corrupted } else { UgcStatus::UpToDate };
            assert_eq!(store.ugc_status(o.published_file_id, o.published_file_id * 10), expected);
        }

        // One download slot: one item at a time, as before.
        slow.gate.store(false, Ordering::SeqCst);
        slow.peak.store(0, Ordering::SeqCst);
        context.max_downloads = 1;
        dl.update_workshop_items(&layout, &items[..3], &context).await;
        assert_eq!(slow.peak.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn no_fallback_when_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let layout = WorkshopLayout::new(dir.path());
        let primary = Fake::failing(BackendKind::Steamroom, broken);
        let secondary = Fake::ok(BackendKind::DepotDownloader);
        let dl = ContentDownloader::new(primary.clone(), Some(secondary.clone()), false);

        let out = dl.update_workshop_items(&layout, &[ITEM], &ctx()).await;
        assert!(out[0].result.is_err());
        assert_eq!(secondary.calls(), 0);
        assert_eq!(layout.load_store().ugc_status(77, 1234), UgcStatus::Corrupted);
    }

    #[tokio::test]
    async fn cancel_never_falls_back() {
        let primary = Fake::failing(BackendKind::Steamroom, || BackendError::Cancelled);
        let secondary = Fake::ok(BackendKind::DepotDownloader);
        let dl = ContentDownloader::new(primary, Some(secondary.clone()), true);
        let req = AppRequest { app_id: 443_030, branch: "public".into(), install_dir: "x".into(), validate: false };
        assert!(matches!(dl.download_app(&req, &ctx()).await, Err(BackendError::Cancelled)));
        assert_eq!(secondary.calls(), 0);
    }

    #[test]
    fn order_follows_settings() {
        let s = BackendSettings { primary: BackendKind::DepotDownloader, ..Default::default() };
        assert_eq!(ContentDownloader::from_settings(&s).primary_kind(), BackendKind::DepotDownloader);
        assert_eq!(
            ContentDownloader::from_settings(&BackendSettings::default()).primary_kind(),
            BackendKind::Steamroom
        );
    }
}
