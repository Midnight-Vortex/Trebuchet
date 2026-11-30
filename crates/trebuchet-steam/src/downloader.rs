//! Runs the selected backend and, if allowed, the other one when it fails.

use crate::backend::{
    AppInstall, AppRequest, BackendError, BackendKind, BackendSettings, ContentBackend, JobContext, UgcInstall,
    WorkshopItem,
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

/// The selected backend with the other one as fallback (`ContentDownloader` of the DepotDownloader fork).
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
        let mut outcomes = Vec::new();
        for item in items.iter().filter(|i| seen.insert(i.published_file_id)) {
            let id = item.published_file_id;
            if ctx.cancel.is_cancelled() {
                outcomes.push(ItemOutcome { published_file_id: id, result: Err(BackendError::Cancelled) });
                continue;
            }
            let dir = layout.item_dir(item.consumer_app_id, id);
            if let Err(e) = std::fs::create_dir_all(&dir) {
                outcomes.push(ItemOutcome { published_file_id: id, result: Err(e.into()) });
                continue;
            }
            store.mark_ugc_started(id);
            save(&store);
            let result = self.download_workshop_item(item, &dir, &item_ctx(item, ctx)).await;
            if let Ok((kind, install)) = &result {
                info!("workshop item {id} installed with {kind} (manifest {})", install.manifest_id);
                store.set_ugc_manifest(id, install.manifest_id);
                save(&store);
            }
            outcomes.push(ItemOutcome { published_file_id: id, result });
        }
        outcomes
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
