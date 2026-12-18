//! The Steam service of Trebuchet (port of `TrebuchetLib/Services/Steam.cs`): one operation at a time, mod
//! details, update status, workshop search, server build and the server instances.
//!
//! Everything that talks to Steam is injected ([`SteamParts`]), so the GUI, the launcher and boulder use
//! [`Steam::with_steamroom`], and the tests use fakes.

use crate::app_info::DEFAULT_BRANCH;
use crate::backend::{AppRequest, BackendSettings, JobContext, WorkshopItem};
use crate::cm::{CmError, SteamCm};
use crate::depot_config::{CONFIG_DIR, DEPOT_CONFIG, DepotConfigStore, UgcStatus};
use crate::downloader::{ContentDownloader, ItemOutcome};
use crate::instances::{InstanceError, InstanceFs, InstancePaths, ServerInstances};
use crate::layout::WorkshopLayout;
use crate::mod_details::{self, IncompatibleMods, ModDetails, PublishedMod, UgcFileStatus, WorkshopChange};
use crate::session::SteamroomSession;
use crate::status::{
    ModProgress, OperationGate, ProgressHub, StatusError, SteamProgress, SteamStatus, app_progress_sink,
};
use crate::storage::{self, RemovedMods};
use crate::webapi::SteamWebApi;
use crate::workshop_search::{self, WorkshopSearchPage, WorkshopSearchRequest};
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use trebuchet_core::GameEdition;
use trebuchet_core::constants::APP_ID_LIVE_CLIENT;

/// After this many build lookups of 0 in a row while idle, the connection is dropped (`ReconnectAfterFailures`).
pub const RECONNECT_AFTER_FAILURES: u32 = 3;

/// Settings of the Steam service (the parts of the Trebuchet settings it reads).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteamSettings {
    /// Download backends and parallel downloads (`Config.MaxDownloads`).
    pub backend: BackendSettings,
    /// "Verify all": check every server file against the manifest (`Config.VerifyAll`).
    pub verify_all: bool,
}

/// Errors of the Steam operations.
#[derive(Debug, thiserror::Error)]
pub enum SteamError {
    /// Another operation runs ("Operation is already on going").
    #[error(transparent)]
    Status(#[from] StatusError),
    #[error("Could not connect to steam")]
    NotConnected(#[source] CmError),
    /// Copying an instance from instance 0 failed or was cancelled.
    #[error(transparent)]
    Instance(#[from] InstanceError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What [`Steam::new`] needs.
pub struct SteamParts {
    /// Directory of the downloaded data (`AppSetup.GetCommonAppDataDirectory`).
    pub data_dir: PathBuf,
    pub edition: GameEdition,
    pub settings: SteamSettings,
    pub cm: Arc<dyn SteamCm>,
    pub web: SteamWebApi,
    pub downloader: ContentDownloader,
    /// Junctions and the copy engine of the OS layer.
    pub fs: Arc<dyn InstanceFs>,
}

/// The Steam service (`Steam.cs`).
pub struct Steam {
    edition: GameEdition,
    layout: WorkshopLayout,
    gate: OperationGate,
    progress: Arc<ProgressHub>,
    cm: Arc<dyn SteamCm>,
    session: Option<Arc<SteamroomSession>>,
    downloader: RwLock<Arc<ContentDownloader>>,
    settings: RwLock<SteamSettings>,
    mods: ModDetails,
    instances: ServerInstances,
    build_lookup_failures: AtomicU32,
}

impl std::fmt::Debug for Steam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Steam")
            .field("edition", &self.edition)
            .field("layout", &self.layout)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl Steam {
    /// The service on the given parts (the constructor of `Steam.cs`).
    pub fn new(parts: SteamParts) -> Self {
        let layout = WorkshopLayout::in_data_dir(&parts.data_dir);
        let paths = InstancePaths::new(&parts.data_dir, parts.edition);
        Self {
            edition: parts.edition,
            mods: ModDetails::new(parts.web, parts.cm.clone(), layout.clone()),
            layout,
            gate: OperationGate::new(),
            progress: Arc::new(ProgressHub::new()),
            cm: parts.cm,
            session: None,
            downloader: RwLock::new(Arc::new(parts.downloader)),
            settings: RwLock::new(parts.settings),
            instances: ServerInstances::new(paths, parts.fs),
            build_lookup_failures: AtomicU32::new(0),
        }
    }

    /// The real service: one steamroom connection for everything, the Web API over reqwest, the backends of the
    /// settings (steamroom and DepotDownloader with the fallback).
    pub fn with_steamroom(
        data_dir: impl Into<PathBuf>,
        edition: GameEdition,
        settings: SteamSettings,
        fs: Arc<dyn InstanceFs>,
    ) -> Result<Self, String> {
        let session = Arc::new(SteamroomSession::new());
        let downloader = ContentDownloader::from_settings_with_session(&settings.backend, session.clone());
        let web = SteamWebApi::with_reqwest()?;
        let cm: Arc<dyn SteamCm> = session.clone();
        let mut steam = Self::new(SteamParts { data_dir: data_dir.into(), edition, settings, cm, web, downloader, fs });
        steam.session = Some(session);
        Ok(steam)
    }

    /// `AppSetup.Edition`.
    pub fn edition(&self) -> GameEdition {
        self.edition
    }

    /// The workshop folder (`AppSetup.GetWorkshopFolder`).
    pub fn layout(&self) -> &WorkshopLayout {
        &self.layout
    }

    /// The server instances of the edition.
    pub fn instances(&self) -> &ServerInstances {
        &self.instances
    }

    /// Takes new settings; the backends are rebuilt when their settings changed (only with steamroom from
    /// [`Steam::with_steamroom`]; otherwise see [`Steam::set_downloader`]).
    pub fn set_settings(&self, settings: SteamSettings) {
        let mut current = self.settings.write().unwrap_or_else(PoisonError::into_inner);
        if current.backend != settings.backend
            && let Some(session) = &self.session
        {
            let downloader = ContentDownloader::from_settings_with_session(&settings.backend, session.clone());
            *self.downloader.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(downloader);
        }
        *current = settings;
    }

    /// Replaces the download backends.
    pub fn set_downloader(&self, downloader: ContentDownloader) {
        *self.downloader.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(downloader);
    }

    fn settings(&self) -> SteamSettings {
        self.settings.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn downloader(&self) -> Arc<ContentDownloader> {
        self.downloader.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn job_context(&self, cancel: &CancellationToken) -> JobContext {
        let mut ctx = JobContext::new(cancel.clone());
        ctx.max_downloads = self.settings().backend.max_downloads.max(1);
        ctx
    }

    // Status, cancellation, progress, connection.

    /// `Steam.Status`.
    pub fn status(&self) -> SteamStatus {
        self.gate.status()
    }

    /// `Steam.StatusChanged`.
    pub fn subscribe_status(&self) -> watch::Receiver<SteamStatus> {
        self.gate.subscribe()
    }

    /// `Steam.CancelOperation`.
    pub fn cancel_operation(&self) {
        self.gate.cancel_operation();
    }

    /// Download progress for the Steam widget and the mod list rows.
    pub fn progress(&self) -> &Arc<ProgressHub> {
        &self.progress
    }

    /// `Steam.IsConnected`.
    pub fn is_connected(&self) -> bool {
        self.cm.is_connected()
    }

    /// `Steam.WaitSteamConnectionAsync`: connects when needed, `true` when logged on.
    pub async fn wait_steam_connection(&self) -> bool {
        if self.cm.is_connected() {
            return true;
        }
        match self.cm.connect().await {
            Ok(()) => true,
            Err(e) => {
                warn!("{e}");
                false
            }
        }
    }

    /// `Steam.Disconnect`.
    pub async fn disconnect(&self) {
        self.cm.disconnect().await;
    }

    // Mods.

    /// `Steam.RequestModDetails` (see [`ModDetails::request`]).
    pub async fn request_mod_details(&self, ids: &[u64], fresh: bool) -> Vec<PublishedMod> {
        self.mods.request(ids, fresh).await
    }

    /// `Steam.ClearModDetailsCache`.
    pub fn clear_mod_details_cache(&self) {
        self.mods.clear_cache();
    }

    /// `Steam.EnsureModsCompatibleWithEdition` for the edition of this service (checked before a client launch).
    pub async fn ensure_mods_compatible_with_edition(&self, ids: &[u64]) -> Result<(), IncompatibleMods> {
        self.mods.ensure_compatible(self.edition, ids).await
    }

    /// `Steam.GetLatestModChange`.
    pub async fn latest_mod_change(&self, mod_id: u64) -> Option<WorkshopChange> {
        self.mods.latest_change(mod_id).await
    }

    /// `Steam.CheckModsForUpdate` (see [`mod_details::check_mods_for_update`]).
    pub fn check_mods_for_update(&self, mods: &[(u64, u64)]) -> Vec<UgcFileStatus> {
        mod_details::check_mods_for_update(&self.layout, mods)
    }

    /// `Steam.GetUGCFileIdsFromStorage`.
    pub fn ugc_file_ids_from_storage(&self) -> Vec<u64> {
        storage::installed_ugc_ids(&self.layout)
    }

    /// Installed mods in no mod list and no sync profile (`Operations.CountUnusedMods`).
    pub fn unused_mods(&self, used: &HashSet<u64>) -> Vec<u64> {
        storage::unused_mods(&self.layout, used)
    }

    /// "Remove unused mods" (`Operations.RemoveUnusedMods`, see [`storage::remove_unused_mods`]).
    pub fn remove_unused_mods(
        &self,
        used: &HashSet<u64>,
        progress: impl FnMut(usize, usize),
    ) -> io::Result<RemovedMods> {
        storage::remove_unused_mods(&self.layout, used, progress)
    }

    /// `Steam.ClearSteamCache`, the first step of "Verify files": forgets the installed manifests of the mods and
    /// of the server, so the next updates verify every file. The C# version kept both in the workshop
    /// `depot.config`; here the server's are in `Instance_0/.DepotDownloader` (where DepotDownloader keeps them).
    pub fn clear_steam_cache(&self) -> io::Result<()> {
        storage::clear_steam_cache(&self.layout)?;
        let server_config = self.instances.paths().instance(0).join(crate::depot_config::CONFIG_DIR);
        match std::fs::remove_dir_all(server_config) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// `Steam.QueryWorkshopSearch`: `None` when Steam gave no answer.
    pub async fn query_workshop_search(&self, request: &WorkshopSearchRequest) -> Option<WorkshopSearchPage> {
        workshop_search::search(self.cm.as_ref(), request).await.ok()
    }

    /// Installs or updates workshop mods (`Steam.UpdateMods`) as the operation `UpdatingMods`.
    ///
    /// The current details tell each mod's app (Live or PTC folder) and version; mods without a file on the
    /// workshop are left out, like the C# version does. Without an answer from the Web API every mod is tried as
    /// a Live mod and the backend looks it up.
    pub async fn update_mods(&self, ids: &[u64]) -> Result<Vec<ItemOutcome>, SteamError> {
        let guard = self.gate.enter(SteamStatus::UpdatingMods)?;
        let details = self.mods.request(ids, true).await;
        let items: Vec<WorkshopItem> = if details.is_empty() {
            let mut seen = HashSet::new();
            ids.iter()
                .filter(|id| seen.insert(**id))
                .map(|&id| WorkshopItem { published_file_id: id, consumer_app_id: APP_ID_LIVE_CLIENT, manifest_id: 0 })
                .collect()
        } else {
            // As DepotDownloader did for the C# version: a mod whose installed manifest is the current one and whose
            // file is there is not looked at again (checking every file of every mod takes long). "Verify all" in
            // the settings checks them all.
            let verify_all = self.settings().verify_all;
            let needed: Vec<&PublishedMod> = details
                .iter()
                .filter(|m| m.has_workshop_file)
                .filter(|m| {
                    verify_all
                        || m.status.status != UgcStatus::UpToDate
                        || self.layout.resolve_mod_file(m.published_file_id).is_none()
                })
                .collect();
            let current = details.iter().filter(|m| m.has_workshop_file).count() - needed.len();
            if current > 0 {
                info!("{current} mods are up to date, {} to download or repair", needed.len());
            }
            needed
                .into_iter()
                .map(|m| WorkshopItem {
                    published_file_id: m.published_file_id,
                    consumer_app_id: if m.consumer_app_id == 0 { APP_ID_LIVE_CLIENT } else { m.consumer_app_id },
                    manifest_id: m.content_id,
                })
                .collect()
        };
        let ctx = self.job_context(guard.token());
        let mod_progress = ModProgress::new(self.progress.clone());
        self.progress.set_mods_total(items.len());
        let titles: std::collections::HashMap<u64, &str> =
            details.iter().map(|m| (m.published_file_id, m.title.as_str())).collect();
        let outcomes = self
            .downloader()
            .update_workshop_items_with(&self.layout, &items, &ctx, |item, ctx| {
                let mut item_ctx = ctx.clone();
                item_ctx.progress = Some(mod_progress.item_sink(item.published_file_id));
                item_ctx.label = titles.get(&item.published_file_id).filter(|t| !t.is_empty()).map(|t| t.to_string());
                item_ctx
            })
            .await;
        for outcome in outcomes.iter().filter(|o| o.result.is_err()) {
            if let Err(e) = &outcome.result {
                warn!("Cannot update the mod {}: {e}", outcome.published_file_id);
            }
        }
        Ok(outcomes)
    }

    // Server.

    /// Build of the `public` branch of the server app (`Steam.GetSteamBuildId`): a fresh PICS lookup, 0 when Steam
    /// gave none. After 3 lookups of 0 in a row while idle the connection is dropped, so the next check connects
    /// again (a connection can go stale while it still counts as logged on).
    pub async fn get_steam_build_id(&self) -> Result<u32, SteamError> {
        self.cm.connect().await.map_err(SteamError::NotConnected)?;
        let build = self.lookup_build_id().await;
        if build != 0 {
            self.build_lookup_failures.store(0, Ordering::SeqCst);
            return Ok(build);
        }
        let failures = self.build_lookup_failures.fetch_add(1, Ordering::SeqCst) + 1;
        if failures >= RECONNECT_AFTER_FAILURES && self.status() == SteamStatus::StandBy {
            self.build_lookup_failures.store(0, Ordering::SeqCst);
            warn!("Steam lookups keep failing, reconnecting to Steam");
            self.cm.disconnect().await;
        }
        Ok(0)
    }

    async fn lookup_build_id(&self) -> u32 {
        match self.cm.app_info(self.edition.server_app_id()).await {
            Ok(Some(info)) => info.build_id(DEFAULT_BRANCH),
            Ok(None) => 0,
            Err(e) => {
                warn!("Cannot retrieve build ID: {e}");
                0
            }
        }
    }

    /// `Steam.GetInstalledInstances`.
    pub fn installed_instances(&self) -> usize {
        self.instances.installed_instances()
    }

    /// `Steam.GetInstanceBuildId`.
    pub fn instance_build_id(&self, instance: usize) -> u64 {
        self.instances.instance_build_id(instance)
    }

    /// `Steam.IsInstanceCopyCurrent`.
    pub fn is_instance_copy_current(&self, instance: usize) -> bool {
        self.instances.is_instance_copy_current(instance)
    }

    /// `Steam.InvalidateInstanceCopies` for `count` instances (`Config.ServerInstanceCount`).
    pub fn invalidate_instance_copies(&self, count: usize) {
        self.instances.invalidate_instance_copies(count);
    }

    /// `Steam.RemoveAllSymbolicLinks`.
    pub fn remove_all_symbolic_links(&self) -> io::Result<()> {
        self.instances.remove_all_symbolic_links()
    }

    /// Updates instance 0 from Steam and copies it to the instances 1..count that are not current
    /// (`Steam.UpdateServerInstances`), as the operation `UpdatingServers`. `Ok(false)` when instance 0 could not
    /// be updated: the other instances are then left untouched.
    pub async fn update_server_instances(&self, count: usize) -> Result<bool, SteamError> {
        if count == 0 {
            return Ok(true);
        }
        let guard = self.gate.enter(SteamStatus::UpdatingServers)?;
        info!("Updating all server instances...");
        // A failed download of instance 0 must not be copied over the working other instances.
        match self.update_server(0, guard.token()).await {
            ServerUpdate::Failed => return Ok(false),
            // Instance 0 kept its old build id: copies with that id would still look current.
            ServerUpdate::ChangedWithUnknownBuild => self.instances.invalidate_instance_copies(count),
            ServerUpdate::Done => {}
        }
        for instance in 1..count {
            // Copying the whole server (many GB) on every start made restarts take minutes: only an outdated or
            // missing copy is replaced.
            if self.instances.is_instance_copy_current(instance) {
                continue;
            }
            self.instances.update_from_instance0(instance, guard.token()).await?;
        }
        Ok(true)
    }

    /// Downloads the server into an instance (`Steam.UpdateServer`).
    async fn update_server(&self, instance: usize, cancel: &CancellationToken) -> ServerUpdate {
        info!("Updating server instance {instance}.");
        let dir = self.instances.paths().instance(instance);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            error!("Failed to update server: {e}");
            return ServerUpdate::Failed;
        }
        // The depots installed before, to tell whether a download without a known build changed anything (both
        // backends record them in the install folder).
        let manifests_before = DepotConfigStore::load(dir.join(CONFIG_DIR).join(DEPOT_CONFIG)).installed_manifest_ids;
        // The build before the download, for a backend that does not report the build it installed
        // (DepotDownloader): a lookup afterwards could name a newer build than the downloaded files.
        let build_before = self.lookup_build_id().await;
        let request = AppRequest {
            app_id: self.edition.server_app_id(),
            branch: DEFAULT_BRANCH.to_string(),
            install_dir: dir,
            validate: self.settings().verify_all,
        };
        let mut ctx = self.job_context(cancel);
        // A new download: the mods of an earlier update leave the view.
        let operation = self.progress.begin_operation();
        self.progress.report(SteamProgress::EMPTY);
        ctx.progress = Some(app_progress_sink(self.progress.clone(), operation));
        match self.downloader().download_app(&request, &ctx).await {
            Ok((kind, install)) => {
                info!("server instance {instance} updated with {kind}");
                let build = install.build_id.filter(|&b| b != 0).unwrap_or(build_before);
                if build == 0 {
                    // 0 means the build is unknown: keep the installed build id instead of overwriting it with 0.
                    warn!("Could not read the server build from Steam, build id of instance {instance} not updated");
                    let unchanged = !install.depots.is_empty()
                        && install.depots.iter().all(|(depot, manifest)| manifests_before.get(depot) == Some(manifest));
                    if !unchanged {
                        return ServerUpdate::ChangedWithUnknownBuild;
                    }
                } else if let Err(e) = self.instances.set_instance_build_id(instance, u64::from(build)) {
                    error!("Failed to update server: {e}");
                    return ServerUpdate::Failed;
                }
                ServerUpdate::Done
            }
            Err(e) => {
                error!("Failed to update server: {e}");
                ServerUpdate::Failed
            }
        }
    }

    /// The status of each mod for the GUI (`Steam.GetUpdatedUGCFileIDs` for one mod).
    pub fn mod_status(&self, published_file_id: u64, current_manifest: u64) -> UgcStatus {
        self.layout.load_store().ugc_status(published_file_id, current_manifest)
    }
}

/// What [`Steam::update_server`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServerUpdate {
    /// The download failed or was cancelled.
    Failed,
    /// The download finished; the build id file names the installed build (or nothing changed).
    Done,
    /// The download finished and changed the installed depots, but Steam named no build: the build id file still
    /// names the build before.
    ChangedWithUnknownBuild,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_info::tests::server_info;
    use crate::backend::{AppInstall, BackendError, BackendKind, ContentBackend, ProgressEvent, UgcInstall};
    use crate::cm::fake::FakeCm;
    use crate::instances::tests::{FakeFs, install};
    use crate::status::SteamProgress;
    use crate::webapi::PublishedFile;
    use crate::webapi::{HttpResponse, HttpTransport};
    use async_trait::async_trait;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    /// Backend that "installs" the server binary, or fails, or waits for the cancellation.
    #[derive(Default)]
    struct FakeBackend {
        build: Option<u32>,
        fail: AtomicBool,
        wait_for_cancel: bool,
        apps: Mutex<Vec<AppRequest>>,
        items: Mutex<Vec<WorkshopItem>>,
    }

    #[async_trait]
    impl ContentBackend for FakeBackend {
        fn kind(&self) -> BackendKind {
            BackendKind::Steamroom
        }

        async fn download_workshop_item(
            &self,
            item: &WorkshopItem,
            dir: &Path,
            ctx: &JobContext,
        ) -> Result<UgcInstall, BackendError> {
            self.items.lock().unwrap().push(*item);
            ctx.report(ProgressEvent::Started { label: "mod".into(), total_bytes: 10 });
            ctx.report(ProgressEvent::Bytes { done: 10, total: 10 });
            ctx.report(ProgressEvent::Finished { label: "mod".into() });
            std::fs::write(dir.join("Mod.pak"), b"pak")?;
            Ok(UgcInstall {
                published_file_id: item.published_file_id,
                consumer_app_id: item.consumer_app_id,
                manifest_id: item.manifest_id.max(1),
                dir: dir.to_path_buf(),
            })
        }

        async fn download_app(&self, request: &AppRequest, ctx: &JobContext) -> Result<AppInstall, BackendError> {
            self.apps.lock().unwrap().push(request.clone());
            if self.wait_for_cancel {
                ctx.cancel.cancelled().await;
                return Err(BackendError::Cancelled);
            }
            if self.fail.load(Ordering::SeqCst) {
                return Err(BackendError::failed(BackendKind::Steamroom, "CDN refused"));
            }
            let bin = request.install_dir.join("ConanSandbox/Binaries/Win64/ConanSandboxServer-Win64-Shipping.exe");
            std::fs::create_dir_all(bin.parent().unwrap())?;
            std::fs::write(bin, b"exe")?;
            ctx.report(ProgressEvent::Started { label: "app".into(), total_bytes: 100 });
            ctx.report(ProgressEvent::Bytes { done: 100, total: 100 });
            Ok(AppInstall { build_id: self.build, depots: vec![(443_031, 1)] })
        }
    }

    /// Web API answering `GetPublishedFileDetails` with fixed files.
    struct FakeWeb(Vec<PublishedFile>);

    #[async_trait]
    impl HttpTransport for FakeWeb {
        async fn post_form(&self, _: &str, form: &[(String, String)], _: Duration) -> Result<HttpResponse, String> {
            let ids: Vec<String> = form.iter().skip(1).map(|(_, v)| v.clone()).collect();
            let files: Vec<_> = self
                .0
                .iter()
                .filter(|f| ids.contains(&f.published_file_id.to_string()))
                .map(|f| serde_json::to_value(f).unwrap())
                .collect();
            let body = serde_json::json!({ "response": { "publishedfiledetails": files } });
            Ok(HttpResponse { status: 200, body: body.to_string().into_bytes() })
        }

        async fn get(&self, _: &str, _: &[(String, String)], _: Duration) -> Result<HttpResponse, String> {
            Err("unused".into())
        }
    }

    struct Setup {
        dir: tempfile::TempDir,
        cm: Arc<FakeCm>,
        backend: Arc<FakeBackend>,
        steam: Steam,
    }

    fn setup(backend: FakeBackend, files: Vec<PublishedFile>) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let cm = Arc::new(FakeCm::online());
        let backend = Arc::new(backend);
        let steam = Steam::new(SteamParts {
            data_dir: dir.path().to_path_buf(),
            edition: GameEdition::Enhanced,
            settings: SteamSettings::default(),
            cm: cm.clone(),
            web: SteamWebApi::new(Arc::new(FakeWeb(files))),
            downloader: ContentDownloader::new(backend.clone(), None, false),
            fs: Arc::new(FakeFs::default()),
        });
        Setup { dir, cm, backend, steam }
    }

    #[test]
    fn futures_can_be_spawned() {
        fn assert_send<T: Send>(_: T) {}
        fn assert_sync<T: Send + Sync>() {}
        assert_sync::<Steam>();
        let s = setup(FakeBackend::default(), Vec::new());
        assert_send(s.steam.update_mods(&[1]));
        assert_send(s.steam.update_server_instances(1));
        assert_send(s.steam.request_mod_details(&[1], true));
        assert_send(s.steam.get_steam_build_id());
        assert_send(s.steam.latest_mod_change(1));
        assert_send(s.steam.ensure_mods_compatible_with_edition(&[1]));
    }

    #[tokio::test]
    async fn updates_instance0_and_copies_only_stale_instances() {
        let s = setup(FakeBackend { build: Some(200), ..Default::default() }, Vec::new());
        let paths = s.steam.instances().paths().clone();
        install(&paths, 1, Some(200));
        install(&paths, 2, Some(100));
        assert!(s.steam.update_server_instances(3).await.unwrap());

        let request = s.backend.apps.lock().unwrap()[0].clone();
        assert_eq!(request.app_id, 443_030);
        assert_eq!(request.branch, "public");
        assert_eq!(request.install_dir, paths.instance(0));
        assert_eq!(s.steam.instance_build_id(0), 200);
        assert!(s.steam.is_instance_copy_current(1));
        assert!(s.steam.is_instance_copy_current(2));
        assert_eq!(s.steam.installed_instances(), 3);
        assert_eq!(s.steam.status(), SteamStatus::StandBy);
        assert_eq!(s.steam.progress().last(), SteamProgress { current: 100, total: 100, published_id: 0 });

        // Nothing to do for zero instances.
        assert!(s.steam.update_server_instances(0).await.unwrap());
        assert_eq!(s.backend.apps.lock().unwrap().len(), 1);
        drop(s.dir);
    }

    #[tokio::test]
    async fn failed_instance0_leaves_the_others_alone() {
        let s = setup(FakeBackend { build: Some(200), ..Default::default() }, Vec::new());
        s.backend.fail.store(true, Ordering::SeqCst);
        let paths = s.steam.instances().paths().clone();
        install(&paths, 0, Some(100));
        install(&paths, 1, Some(50));
        assert!(!s.steam.update_server_instances(2).await.unwrap());
        assert_eq!(s.steam.instance_build_id(0), 100);
        assert_eq!(s.steam.instance_build_id(1), 50);
    }

    #[tokio::test]
    async fn unknown_build_keeps_the_build_file() {
        // The backend reports no build and Steam knows none either.
        let s = setup(FakeBackend::default(), Vec::new());
        let paths = s.steam.instances().paths().clone();
        install(&paths, 0, Some(100));
        assert!(s.steam.update_server_instances(1).await.unwrap());
        assert_eq!(s.steam.instance_build_id(0), 100);

        // DepotDownloader reports no build: the one Steam named before the download is written.
        s.cm.apps.lock().unwrap().insert(443_030, Ok(server_info()));
        assert!(s.steam.update_server_instances(1).await.unwrap());
        assert_eq!(s.steam.instance_build_id(0), 20_512_345);
    }

    #[tokio::test]
    async fn unknown_build_after_a_change_makes_the_copies_again() {
        // The backend reports no build and Steam knows none either; the download installs manifest 1.
        let s = setup(FakeBackend::default(), Vec::new());
        let paths = s.steam.instances().paths().clone();
        install(&paths, 0, Some(100));
        install(&paths, 1, Some(100));
        let set_installed = |manifest: u64| {
            let mut store = DepotConfigStore::load(paths.instance(0).join(CONFIG_DIR).join(DEPOT_CONFIG));
            store.installed_manifest_ids.insert(443_031, manifest);
            store.save().unwrap();
        };
        set_installed(0);
        std::fs::write(paths.instance(0).join("new.txt"), b"new").unwrap();
        assert!(s.steam.update_server_instances(2).await.unwrap());
        assert_eq!(s.steam.instance_build_id(0), 100, "the build stays unknown");
        assert!(paths.instance(1).join("new.txt").is_file(), "the changed instance 0 is copied again");
        assert!(s.steam.is_instance_copy_current(1));

        // Nothing changed: the copies stay.
        set_installed(1);
        std::fs::write(paths.instance(0).join("newer.txt"), b"newer").unwrap();
        assert!(s.steam.update_server_instances(2).await.unwrap());
        assert!(!paths.instance(1).join("newer.txt").exists(), "an unchanged instance 0 is not copied again");
    }

    #[tokio::test]
    async fn one_operation_and_cancel() {
        let s = setup(FakeBackend { wait_for_cancel: true, ..Default::default() }, Vec::new());
        {
            let _running = s.steam.gate.enter(SteamStatus::UpdatingMods).unwrap();
            let err = s.steam.update_server_instances(2).await.unwrap_err();
            assert_eq!(err.to_string(), "Operation is already on going");
            assert!(matches!(s.steam.update_mods(&[1]).await, Err(SteamError::Status(StatusError::AlreadyOnGoing))));
        }
        let mut status = s.steam.subscribe_status();
        let (updated, ()) = tokio::join!(s.steam.update_server_instances(2), async {
            status.wait_for(|st| *st == SteamStatus::UpdatingServers).await.unwrap();
            s.steam.cancel_operation();
        });
        assert!(!updated.unwrap(), "a cancelled download is a failed one");
        assert_eq!(s.steam.status(), SteamStatus::StandBy);
    }

    #[tokio::test]
    async fn build_id_and_reconnect_after_three_failures() {
        let s = setup(FakeBackend::default(), Vec::new());
        for _ in 0..2 {
            assert_eq!(s.steam.get_steam_build_id().await.unwrap(), 0);
        }
        assert_eq!(s.cm.disconnects.load(Ordering::SeqCst), 0);
        assert_eq!(s.steam.get_steam_build_id().await.unwrap(), 0);
        assert_eq!(s.cm.disconnects.load(Ordering::SeqCst), 1, "third failure drops the connection");

        // Busy: no reconnect, the count goes on.
        {
            let _busy = s.steam.gate.enter(SteamStatus::UpdatingMods).unwrap();
            for _ in 0..3 {
                s.steam.get_steam_build_id().await.unwrap();
            }
        }
        assert_eq!(s.cm.disconnects.load(Ordering::SeqCst), 1);
        s.steam.get_steam_build_id().await.unwrap();
        assert_eq!(s.cm.disconnects.load(Ordering::SeqCst), 2, "idle again: reconnects at once");

        s.cm.apps.lock().unwrap().insert(443_030, Ok(server_info()));
        assert_eq!(s.steam.get_steam_build_id().await.unwrap(), 20_512_345);
        assert_eq!(s.steam.build_lookup_failures.load(Ordering::SeqCst), 0);

        let offline = setup(FakeBackend::default(), Vec::new());
        offline.cm.connectable.store(false, Ordering::SeqCst);
        let err = offline.steam.get_steam_build_id().await.unwrap_err();
        assert_eq!(err.to_string(), "Could not connect to steam");
    }

    fn published(id: u64, app: u32, manifest: &str) -> PublishedFile {
        PublishedFile {
            published_file_id: id,
            consumer_app_id: app,
            hcontent_file: manifest.into(),
            title: format!("Mod {id}"),
            tags: vec![crate::webapi::SteamTag { tag: "Enhanced".into() }],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn update_mods_with_progress_per_mod() {
        let s = setup(
            FakeBackend::default(),
            vec![published(1, 440_900, "11"), published(2, 931_180, "22"), published(3, 440_900, "")],
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        s.steam.progress().set_sink(Some(Arc::new(move |p| sink.lock().unwrap().push(p))));

        let outcomes = s.steam.update_mods(&[1, 2, 3, 1]).await.unwrap();
        assert_eq!(outcomes.len(), 2, "mod 3 has no file on the workshop");
        let items = s.backend.items.lock().unwrap().clone();
        assert_eq!(items[0], WorkshopItem { published_file_id: 1, consumer_app_id: 440_900, manifest_id: 11 });
        assert_eq!(items[1], WorkshopItem { published_file_id: 2, consumer_app_id: 931_180, manifest_id: 22 });
        assert!(s.steam.layout().item_dir(931_180, 2).join("Mod.pak").exists());
        assert_eq!(s.steam.mod_status(1, 11), UgcStatus::UpToDate);
        assert_eq!(s.steam.ugc_file_ids_from_storage(), [1, 2]);
        assert_eq!(
            s.steam.check_mods_for_update(&[(1, 11), (2, 23)]),
            [UgcFileStatus::new(1, UgcStatus::UpToDate), UgcFileStatus::new(2, UgcStatus::Updatable)]
        );

        let seen = seen.lock().unwrap();
        assert!(seen.contains(&SteamProgress { current: 10, total: 10, published_id: 1 }));
        assert!(seen.contains(&SteamProgress { current: 10, total: 10, published_id: 2 }));
        assert_eq!(*seen.last().unwrap(), SteamProgress { current: 20, total: 20, published_id: 0 });
        assert_eq!(s.steam.status(), SteamStatus::StandBy);
    }

    // The "Update mods" buttons: current mods whose file is there are not downloaded or checked again (that took
    // long for big lists); a file that is gone is fetched again; "verify all" checks every mod.
    #[tokio::test]
    async fn an_update_skips_mods_that_are_current_and_on_disk() {
        let s = setup(FakeBackend::default(), vec![published(1, 440_900, "11"), published(2, 440_900, "22")]);
        s.steam.update_mods(&[1, 2]).await.unwrap();
        assert_eq!(s.backend.items.lock().unwrap().len(), 2, "missing mods are downloaded");

        let outcomes = s.steam.update_mods(&[1, 2]).await.unwrap();
        assert!(outcomes.is_empty(), "both are current");
        assert_eq!(s.backend.items.lock().unwrap().len(), 2);

        std::fs::remove_file(s.steam.layout().item_dir(440_900, 2).join("Mod.pak")).unwrap();
        s.steam.update_mods(&[1, 2]).await.unwrap();
        let items = s.backend.items.lock().unwrap().clone();
        assert_eq!(items.len(), 3, "the store says current, but the file is gone");
        assert_eq!(items[2].published_file_id, 2);

        s.steam.set_settings(SteamSettings { verify_all: true, ..SteamSettings::default() });
        s.steam.update_mods(&[1, 2]).await.unwrap();
        assert_eq!(s.backend.items.lock().unwrap().len(), 5, "verify all looks at every mod");
    }

    #[tokio::test]
    async fn verify_files_and_unused_mods() {
        let s = setup(FakeBackend::default(), vec![published(1, 440_900, "11"), published(2, 440_900, "22")]);
        s.steam.update_mods(&[1, 2]).await.unwrap();
        let used: HashSet<u64> = [2].into();
        assert_eq!(s.steam.unused_mods(&used), [1]);
        let removed = s.steam.remove_unused_mods(&used, |_, _| {}).unwrap();
        assert_eq!(removed.ids, [1]);
        assert!(!s.steam.layout().item_dir(440_900, 1).exists());

        let paths = s.steam.instances().paths().clone();
        install(&paths, 0, Some(5));
        install(&paths, 1, Some(5));
        let server_store = paths.instance(0).join(".DepotDownloader").join("depot.config");
        let mut store = crate::depot_config::DepotConfigStore::load(&server_store);
        store.installed_manifest_ids.insert(443_031, 1);
        store.save().unwrap();
        s.steam.clear_steam_cache().unwrap();
        assert!(!server_store.exists(), "the server is verified too");
        assert!(paths.server_binary(0).exists());
        s.steam.invalidate_instance_copies(2);
        s.steam.clear_mod_details_cache();
        assert_eq!(s.steam.mod_status(2, 22), UgcStatus::Missing);
        assert!(!s.steam.is_instance_copy_current(1));
        assert_eq!(s.steam.instance_build_id(0), 5);
    }

    #[tokio::test]
    async fn edition_check_and_search_pass_through() {
        let mut legacy = published(5, 440_900, "55");
        legacy.title = "Old Pak".into();
        legacy.tags = vec![crate::webapi::SteamTag { tag: "legacy".into() }];
        let s = setup(FakeBackend::default(), vec![legacy, published(6, 440_900, "66")]);
        let err = s.steam.ensure_mods_compatible_with_edition(&[5, 6]).await.unwrap_err();
        assert_eq!(err.titles, ["Old Pak"]);
        assert_eq!(s.steam.request_mod_details(&[6], false).await[0].title, "Mod 6");

        let request = WorkshopSearchRequest::for_edition(GameEdition::Enhanced, "x", 1);
        assert_eq!(s.steam.query_workshop_search(&request).await.unwrap().max_page, 1);
        *s.cm.query.lock().unwrap() = Some(Err(CmError::Failed { request: "q".into(), reason: "down".into() }));
        assert!(s.steam.query_workshop_search(&request).await.is_none());
        assert!(s.steam.wait_steam_connection().await);
        assert!(s.steam.is_connected());
    }
}
