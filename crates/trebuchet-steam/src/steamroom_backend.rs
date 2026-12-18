//! Primary backend: the `steamroom` crates, inside the process, with an anonymous login
//! (the C# Trebuchet logs on anonymously too).
//!
//! Requests to Steam go through a shared [`SteamroomSession`]; the files come from the CDN with a `DepotJob` per
//! depot that verifies what is already there, so an update only fetches what changed.

use crate::app_info::{AppInfo, DEFAULT_BRANCH, DepotFilter, ManifestLookup};
use crate::backend::{
    AppInstall, AppRequest, BackendError, BackendKind, ContentBackend, JobContext, ProgressEvent, UgcInstall,
    WorkshopItem,
};
use crate::cm::{CmError, SteamCm};
use crate::depot_config::{CONFIG_DIR, DEPOT_CONFIG, DepotConfigStore, INVALID_MANIFEST_ID};
use crate::session::SteamroomSession;
use async_trait::async_trait;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use steamroom::cdn::{CdnClient, CdnServer, CdnServerPool};
use steamroom::depot::ChunkId;
use steamroom::depot::manifest::{DepotManifest, ManifestFile};
use steamroom::depot::{DepotId, DepotKey, ManifestId};
use steamroom::enums::DepotFileFlags;
use steamroom_client::download::{BoxError, CdnChunkFetcher, ChunkFetcher, DepotJob, OldChunkLoc};
use steamroom_client::event::DownloadEvent;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

const KIND: BackendKind = BackendKind::Steamroom;
/// How often the progress of a depot is reported at most (the window repaints four times a second).
const REPORT_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// The done bytes of a depot from the events of `DepotJob`. Its `DepotProgress` only comes when a whole file is
/// done, and a mod is mostly one big .pak: the bar stood at 0 % until the end. Every chunk written (fetched, or
/// reused from the old file) counts at once.
#[derive(Debug, Default)]
struct DepotBytes {
    /// Bytes of the files done, as the last `DepotProgress` said (skipped files that matched count in it).
    files_done: u64,
    /// Bytes of the file under way.
    current_file: u64,
}

impl DepotBytes {
    /// The done bytes after `event`, `None` when it changes nothing.
    fn on_event(&mut self, event: &DownloadEvent) -> Option<u64> {
        match event {
            DownloadEvent::DepotProgress { completed_bytes, .. } => {
                self.files_done = *completed_bytes;
                self.current_file = 0;
            }
            DownloadEvent::FileStarted { .. } => {
                self.current_file = 0;
                return None;
            }
            DownloadEvent::ChunkCompleted { bytes } => self.current_file += bytes,
            _ => return None,
        }
        Some(self.files_done + self.current_file)
    }
}

/// Sends the done bytes of the events of a `DepotJob` to `report`. One report per chunk would be thousands for a
/// big pak: the first goes out at once, then at most one every `every`. A count held back is sent when its time
/// comes even if no further chunk arrives (a stall), and the last one when the job ends.
async fn forward_progress(
    mut events: tokio::sync::mpsc::UnboundedReceiver<DownloadEvent>,
    every: std::time::Duration,
    report: impl Fn(u64),
) {
    let mut bytes = DepotBytes::default();
    let mut sent_at: Option<tokio::time::Instant> = None;
    let mut pending: Option<u64> = None;
    loop {
        let event = match (pending, sent_at) {
            (Some(done), Some(at)) => tokio::select! {
                event = events.recv() => event,
                () = tokio::time::sleep_until(at + every) => {
                    report(done);
                    sent_at = Some(tokio::time::Instant::now());
                    pending = None;
                    continue;
                }
            },
            _ => events.recv().await,
        };
        let Some(event) = event else { break };
        if let Some(done) = bytes.on_event(&event) {
            if sent_at.is_none_or(|at| at.elapsed() >= every) {
                report(done);
                sent_at = Some(tokio::time::Instant::now());
                pending = None;
            } else {
                pending = Some(done);
            }
        }
    }
    if let Some(done) = pending {
        report(done);
    }
}

/// A task that ends when its handle is dropped.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The CDN fetcher, ended by a cancel. `DepotJob` starts every chunk as a task of its own, which dropping the job
/// does not stop; after a cancel the chunks not fetched yet fail at once instead of still being downloaded.
struct CancellableFetcher<F> {
    inner: F,
    cancel: CancellationToken,
    /// Told the size of every chunk that came from the CDN.
    on_fetched: Box<dyn Fn(u64) + Send + Sync>,
    /// The limit shared with the other items of the operation: a request waits for a free one and holds it only
    /// while the CDN answers (a retry of the job asks again).
    limit: Option<Arc<tokio::sync::Semaphore>>,
}

impl<F: ChunkFetcher> ChunkFetcher for CancellableFetcher<F> {
    async fn fetch_chunk(&self, depot_id: DepotId, chunk_id: &ChunkId) -> Result<bytes::Bytes, BoxError> {
        // Cancelled before: the CDN is not asked at all.
        if self.cancel.is_cancelled() {
            return Err("cancelled".into());
        }
        let _permit = match &self.limit {
            Some(limit) => tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err("cancelled".into()),
                permit = limit.clone().acquire_owned() => Some(permit.map_err(|e| -> BoxError { Box::new(e) })?),
            },
            None => None,
        };
        let chunk = tokio::select! {
            biased;
            () = self.cancel.cancelled() => return Err("cancelled".into()),
            chunk = tokio::time::timeout(CHUNK_TIMEOUT, self.inner.fetch_chunk(depot_id, chunk_id)) => match chunk {
                Ok(chunk) => chunk,
                Err(_) => Err(format!("no answer from the CDN in {} s", CHUNK_TIMEOUT.as_secs()).into()),
            },
        };
        if let Ok(bytes) = &chunk {
            (self.on_fetched)(bytes.len() as u64);
        }
        chunk
    }
}

/// `work`, ended by a cancel at any await (Steam requests of the preparation can stall too).
async fn cancellable<T>(
    ctx: &JobContext,
    work: impl std::future::Future<Output = Result<T, BackendError>>,
) -> Result<T, BackendError> {
    if ctx.cancel.is_cancelled() {
        return Err(BackendError::Cancelled);
    }
    tokio::select! {
        biased;
        () = ctx.cancel.cancelled() => Err(BackendError::Cancelled),
        result = work => result,
    }
}
/// CDN servers asked for per job.
const CDN_SERVERS: u32 = 20;
/// Folder of the saved manifests below the install directory (the one steamroom uses).
pub const MANIFEST_CACHE_DIR: &str = "manifests";

fn failed(e: impl std::fmt::Display) -> BackendError {
    BackendError::failed(KIND, e)
}

fn from_cm(e: CmError) -> BackendError {
    match e {
        CmError::NotConnected(reason) => BackendError::unavailable(KIND, reason),
        other => failed(other),
    }
}

/// steamroom backend; all its requests share one [`SteamroomSession`].
pub struct SteamroomBackend {
    session: Arc<SteamroomSession>,
    /// Depot keys of the workshop apps (one per app, the same for every mod; they never change).
    depot_keys: tokio::sync::Mutex<HashMap<u32, DepotKey>>,
    /// CDN servers and one HTTP client for the workshop items of an operation (see [`WorkshopCdn`]).
    workshop_cdn: tokio::sync::Mutex<Option<WorkshopCdn>>,
}

/// How long the CDN servers of the workshop downloads are kept: the items of one update share them.
const WORKSHOP_CDN_FOR: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Longest wait for one chunk from the CDN: reqwest has no limit of its own, so a hanging request held its download
/// slot for good. Generous, for slow lines with all slots busy; the job asks again after it.
const CHUNK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// The CDN of the workshop items: one fetcher (HTTP client with its connections, server pool with its cool-downs)
/// shared by every item, instead of two new clients and one server list per item. Workshop chunks need no token.
struct WorkshopCdn {
    fetched_at: std::time::Instant,
    fetcher: Arc<CdnChunkFetcher>,
}

/// One connection per app download, first used by a missing manifest or a repair chunk.
struct AppCdn {
    session: Arc<SteamroomSession>,
    connection: tokio::sync::OnceCell<Result<AppConnection, BackendError>>,
}

struct AppConnection {
    host: String,
    fetcher: tokio::sync::RwLock<CdnChunkFetcher>,
}

impl AppCdn {
    async fn get(&self) -> Result<&AppConnection, BackendError> {
        let result = self
            .connection
            .get_or_init(|| async {
                let servers = SteamroomBackend::cdn_servers(&self.session).await?;
                let host = servers[0].host.clone();
                let client = CdnClient::new().map_err(failed)?;
                let fetcher = CdnChunkFetcher::new(client, CdnServerPool::new(servers), None);
                Ok(AppConnection { host, fetcher: tokio::sync::RwLock::new(fetcher) })
            })
            .await;
        result.as_ref().map_err(|error| match error {
            BackendError::Unavailable { reason, .. } => BackendError::unavailable(KIND, reason),
            BackendError::Failed { reason, .. } => failed(reason),
            other => failed(other),
        })
    }
}

/// The chunk source of a workshop item or a server depot.
enum JobFetcher {
    Shared(Arc<CdnChunkFetcher>),
    Server(Arc<AppCdn>),
}

impl ChunkFetcher for JobFetcher {
    async fn fetch_chunk(&self, depot_id: DepotId, chunk_id: &ChunkId) -> Result<bytes::Bytes, BoxError> {
        match self {
            Self::Shared(fetcher) => fetcher.fetch_chunk(depot_id, chunk_id).await,
            Self::Server(cdn) => cdn.get().await?.fetcher.read().await.fetch_chunk(depot_id, chunk_id).await,
        }
    }
}

impl Default for SteamroomBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SteamroomBackend {
    /// Backend with a connection of its own.
    pub fn new() -> Self {
        Self::with_session(Arc::new(SteamroomSession::new()))
    }

    /// Backend on a connection that the other Steam requests use too (one session, like the C# version).
    pub fn with_session(session: Arc<SteamroomSession>) -> Self {
        Self { session, depot_keys: Default::default(), workshop_cdn: Default::default() }
    }

    /// The depot key of a workshop app, asked for once.
    async fn workshop_depot_key(&self, app: u32) -> Result<DepotKey, BackendError> {
        let mut keys = self.depot_keys.lock().await;
        if let Some(key) = keys.get(&app) {
            return Ok(key.clone());
        }
        let key = self.session.depot_key(app, app).await.map_err(from_cm)?;
        keys.insert(app, key.clone());
        Ok(key)
    }

    /// The shared workshop CDN, fetched again after [`WORKSHOP_CDN_FOR`] (items waiting meanwhile get the new one).
    async fn workshop_cdn(&self) -> Result<Arc<CdnChunkFetcher>, BackendError> {
        let mut cdn = self.workshop_cdn.lock().await;
        if let Some(cached) = cdn.as_ref().filter(|c| c.fetched_at.elapsed() < WORKSHOP_CDN_FOR) {
            return Ok(cached.fetcher.clone());
        }
        let servers = Self::cdn_servers(&self.session).await?;
        let client = CdnClient::new().map_err(failed)?;
        let fetcher = Arc::new(CdnChunkFetcher::new(client, CdnServerPool::new(servers), None));
        *cdn = Some(WorkshopCdn { fetched_at: std::time::Instant::now(), fetcher: fetcher.clone() });
        Ok(fetcher)
    }

    /// Version (manifest), app and title of a workshop item from Steam (`PublishedFile.GetDetails`).
    async fn cm_details(&self, item: &WorkshopItem, ctx: &JobContext) -> Result<(u64, u32, String), BackendError> {
        let details = cancellable(ctx, async {
            self.session.published_file_details(item.consumer_app_id, &[item.published_file_id]).await.map_err(from_cm)
        })
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| failed(format!("workshop item {} is unknown", item.published_file_id)))?;
        let manifest_id = details.hcontent_file.unwrap_or(0);
        if manifest_id == 0 {
            // Old items that are a single file behind `file_url` have no manifest. Not seen for Conan Exiles
            // mods; DepotDownloader handles them, so the fallback takes over.
            return Err(failed(format!("workshop item {} has no depot content", item.published_file_id)));
        }
        let app = details.consumer_appid.filter(|&a| a != 0).unwrap_or(item.consumer_app_id);
        Ok((manifest_id, app, details.title.unwrap_or_default()))
    }

    /// After a failed workshop download the next item asks Steam for CDN servers again.
    async fn forget_workshop_cdn(&self) {
        *self.workshop_cdn.lock().await = None;
    }

    /// The connection of this backend.
    pub fn session(&self) -> &Arc<SteamroomSession> {
        &self.session
    }

    async fn cdn_servers(session: &SteamroomSession) -> Result<Vec<CdnServer>, BackendError> {
        let servers = session.cdn_servers(CDN_SERVERS).await.map_err(from_cm)?;
        if servers.is_empty() {
            return Err(failed("Steam returned no CDN servers"));
        }
        Ok(servers)
    }

    async fn workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &Path,
        ctx: &JobContext,
    ) -> Result<UgcInstall, BackendError> {
        // Shown at once (row and Steam card), while details, key, CDN servers and manifest are fetched; the size
        // follows with the manifest.
        ctx.report(ProgressEvent::Started { label: item.published_file_id.to_string(), total_bytes: 0 });
        // The Steam requests of the preparation end with a cancel too (they can stall); the download handles its own
        // cancel, which also waits for its progress forwarding to stop.
        // The Web API told the version and app of the update already (with the title in the context): Steam is asked
        // again only when it did not, or when that manifest cannot be fetched (a newer version came out since).
        let from_web_api = item.manifest_id != 0;
        let (mut manifest_id, mut app, mut title) = if from_web_api {
            (item.manifest_id, item.consumer_app_id, ctx.label.clone().unwrap_or_default())
        } else {
            self.cm_details(item, ctx).await?
        };
        debug!("workshop item {} \"{title}\": manifest {manifest_id}", item.published_file_id);

        let cdn = cancellable(ctx, self.workshop_cdn()).await?;
        let mut depot_key = cancellable(ctx, self.workshop_depot_key(app)).await?;
        let fetch = async |app: u32, manifest_id: u64, key: DepotKey| {
            let depot = DepotPlan { depot_id: app, manifest_id, key, containing_app: app, branch: None };
            cancellable(ctx, self.fetch_manifest(&cdn.cdn, &cdn.pool, None, &depot)).await
        };
        // The manifest of the installed version is kept in the folder of the item (each item has its own): files the
        // update no longer has are deleted, unchanged ones are kept.
        let installed = load_installed_manifest(dir, app, &depot_key);
        let first_app = app;
        let fetched = match installed {
            Some((installed, ref manifest)) if installed == manifest_id => {
                FetchedManifest { manifest: manifest.clone(), bytes: None, auth_token: None }
            }
            _ => match fetch(app, manifest_id, depot_key.clone()).await {
                Ok(fetched) => fetched,
                Err(e) if from_web_api && !matches!(e, BackendError::Cancelled) => {
                    let (cm_manifest, cm_app, cm_title) = self.cm_details(item, ctx).await?;
                    if (cm_manifest, cm_app) == (manifest_id, app) {
                        // The same version: the CDN failed, the next item asks for servers again.
                        self.forget_workshop_cdn().await;
                        return Err(e);
                    }
                    debug!("workshop item {}: manifest {cm_manifest} from Steam instead", item.published_file_id);
                    (manifest_id, app, title) = (cm_manifest, cm_app, cm_title);
                    depot_key = cancellable(ctx, self.workshop_depot_key(app)).await?;
                    fetch(app, manifest_id, depot_key.clone()).await?
                }
                Err(e) => {
                    if !matches!(e, BackendError::Cancelled) {
                        self.forget_workshop_cdn().await;
                    }
                    return Err(e);
                }
            },
        };
        let depot = DepotPlan { depot_id: app, manifest_id, key: depot_key.clone(), containing_app: app, branch: None };
        let old = if app == first_app { installed } else { load_installed_manifest(dir, app, &depot_key) };
        let old = old.as_ref().filter(|(installed, _)| *installed != manifest_id).map(|(_, manifest)| manifest);

        let label = if title.is_empty() { item.published_file_id.to_string() } else { title };
        let total = manifest_size(&fetched.manifest);
        ctx.report(ProgressEvent::Started { label: label.clone(), total_bytes: total });
        // A real update (another version was installed): the files differ, hashing them first would only take time
        // with the bar at 0 %. Their unchanged chunks are still taken from the old file and count in the progress.
        let verify = old.is_none();
        let source = JobFetcher::Shared(cdn.clone());
        let stats = match self.run_depot_job(&depot, &fetched, old, dir, ctx, source, (0, total), verify).await {
            Ok(stats) => stats,
            Err(e) => {
                if !matches!(e, BackendError::Cancelled) {
                    self.forget_workshop_cdn().await;
                }
                return Err(e);
            }
        };
        if let Some(bytes) = &fetched.bytes
            && let Err(e) = store_cached_manifest(dir, app, manifest_id, bytes)
        {
            warn!("cannot keep the manifest of workshop item {}: {e}", item.published_file_id);
        }
        ctx.report(ProgressEvent::Finished { label });
        debug!(
            "workshop item {}: {} files written, {} kept, {} bytes",
            item.published_file_id, stats.files_completed, stats.files_skipped, stats.bytes_downloaded
        );
        Ok(UgcInstall {
            published_file_id: item.published_file_id,
            consumer_app_id: app,
            manifest_id,
            dir: dir.to_path_buf(),
        })
    }

    /// Downloads a manifest from the CDN and decrypts its file names.
    async fn fetch_manifest(
        &self,
        cdn: &CdnClient,
        pool: &CdnServerPool,
        // The server to ask for a CDN token for (server files); workshop items need none.
        auth_host: Option<&str>,
        depot: &DepotPlan,
    ) -> Result<FetchedManifest, BackendError> {
        let request_code = match self
            .session
            .manifest_request_code(depot.containing_app, depot.depot_id, depot.manifest_id, depot.branch.clone())
            .await
        {
            Ok(code) => code,
            Err(e @ CmError::NotConnected(_)) => return Err(from_cm(e)),
            Err(e) => {
                debug!("manifest request code failed ({e}), trying without");
                0
            }
        };
        let auth_token = match auth_host {
            Some(host) => self.session.cdn_auth_token(depot.containing_app, depot.depot_id, host).await,
            None => None,
        };
        let data = cdn
            .download_manifest_pooled(
                pool,
                DepotId(depot.depot_id),
                ManifestId(depot.manifest_id),
                request_code,
                auth_token.as_deref(),
            )
            .await
            .map_err(failed)?;
        let bytes = unzip_manifest(&data)?;
        let manifest = parse_manifest(&bytes, &depot.key)?;
        Ok(FetchedManifest { manifest, bytes: Some(bytes), auth_token })
    }

    /// Runs one `DepotJob` with verification; `old` is the installed manifest, whose files that are gone from the
    /// new one are deleted. Progress is reported as `done_before + done` of `grand_total`.
    #[allow(clippy::too_many_arguments)]
    async fn run_depot_job(
        &self,
        depot: &DepotPlan,
        fetched: &FetchedManifest,
        old: Option<&DepotManifest>,
        dir: &Path,
        ctx: &JobContext,
        source: JobFetcher,
        (done_before, grand_total): (u64, u64),
        verify: bool,
    ) -> Result<steamroom_client::download::DownloadStats, BackendError> {
        let (event_tx, event_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut builder = DepotJob::builder()
            .depot_id(DepotId(depot.depot_id))
            .depot_key(depot.key.clone())
            .install_dir(dir.to_path_buf())
            // With a shared limit the job may use all of it (the limit holds the items together to it).
            .max_downloads(ctx.chunk_limit.as_ref().map_or(ctx.max_downloads, |limit| limit.slots).max(1))
            // With `verify`, files that already match the manifest are kept untouched (they are hashed first).
            .verify(verify)
            .event_sender(event_tx);
        if let Some(old) = old {
            builder = builder
                .old_manifest_files(old.files.iter().map(ManifestFile::normalized_path).collect())
                .old_file_layouts(old_file_layouts(old));
        }
        let job = builder.build().map_err(failed)?;

        let progress_ctx = ctx.clone();
        // Aborted when dropped: also when a cancel drops this whole job from outside (see `cancellable`), so no
        // progress of it arrives after the operation ended.
        let mut forward = AbortOnDrop(tokio::spawn(forward_progress(event_rx, REPORT_EVERY, move |done| {
            let done = (done_before + done).min(grand_total);
            progress_ctx.report(ProgressEvent::Bytes { done, total: grand_total });
        })));

        // A token of this attempt only, cancelled however it ends (failure, cancel, or dropped from outside): the
        // chunk tasks the job started on their own stop fetching, so a failed attempt does not go on downloading
        // beside the fallback or the next mod. A cancel of the whole operation reaches it as well.
        let attempt = ctx.cancel.child_token();
        let _stop_chunks = attempt.clone().drop_guard();
        let network = ctx.clone();
        let this_attempt = attempt.clone();
        let fetcher = Arc::new(CancellableFetcher {
            inner: source,
            cancel: attempt,
            // Only what comes over the network counts for the speed (chunks taken from the old file do not). A chunk
            // task still running after its attempt ended reports nothing more.
            on_fetched: Box::new(move |bytes| {
                if !this_attempt.is_cancelled() {
                    network.report(ProgressEvent::Downloaded { bytes });
                }
            }),
            limit: ctx.chunk_limit.as_ref().map(|limit| limit.permits.clone()),
        });
        let result = {
            let download = job.download(&fetched.manifest, fetcher);
            tokio::pin!(download);
            tokio::select! {
                biased;
                () = ctx.cancel.cancelled() => None,
                result = &mut download => Some(result),
            }
        };
        // The job owns the sender: dropping it ends the forwarding task. After a cancel or a failure the chunk tasks
        // the job started on their own can still hold copies of it until they end, so the forwarding is stopped
        // instead of waited for (it waited for the whole file before); only a finished job flushes its last count.
        // Awaiting the aborted task makes sure no report of it comes after this returns.
        drop(job);
        if result.is_none() {
            info!("Download cancelled");
        }
        if !matches!(result, Some(Ok(_))) {
            forward.0.abort();
        }
        let _ = (&mut forward.0).await;
        match result {
            None => Err(BackendError::Cancelled),
            Some(Err(e)) => Err(failed(e)),
            Some(Ok(stats)) => Ok(stats),
        }
    }

    /// `DownloadAppAsync` of the DepotDownloader fork over steamroom: PICS app info, the depots of the branch for
    /// Windows, their manifests, one verifying `DepotJob` per depot. The installed manifests are recorded in
    /// `<install dir>/.DepotDownloader/depot.config` like DepotDownloader does, so both backends agree on them.
    async fn app(&self, request: &AppRequest, ctx: &JobContext) -> Result<AppInstall, BackendError> {
        let plan = cancellable(ctx, plan_app_download(self.session.as_ref(), request, &DepotFilter::windows())).await?;
        let cdn = Arc::new(AppCdn { session: self.session.clone(), connection: Default::default() });
        self.install_plan(request, ctx, plan, cdn).await
    }

    async fn install_plan(
        &self,
        request: &AppRequest,
        ctx: &JobContext,
        plan: AppPlan,
        cdn: Arc<AppCdn>,
    ) -> Result<AppInstall, BackendError> {
        let dir = &request.install_dir;
        let store_path = dir.join(CONFIG_DIR).join(DEPOT_CONFIG);
        let mut store = {
            let (dir, store_path) = (dir.clone(), store_path.clone());
            blocking(move || std::fs::create_dir_all(&dir).map(|()| DepotConfigStore::load(store_path))).await?
        };

        let mut work = Vec::new();
        for depot in &plan.depots {
            if ctx.cancel.is_cancelled() {
                return Err(BackendError::Cancelled);
            }
            let installed =
                store.installed_manifest_ids.get(&depot.depot_id).copied().filter(|&m| m != INVALID_MANIFEST_ID);
            let old = match installed {
                Some(manifest_id) => {
                    let (dir, depot_id, key) = (dir.clone(), depot.depot_id, depot.key.clone());
                    blocking(move || Ok(load_cached_manifest(&dir, depot_id, manifest_id, &key))).await?
                }
                None => None,
            };
            let fetched = match (&old, installed == Some(depot.manifest_id)) {
                (Some(old), true) => {
                    info!("Already have manifest {} for depot {}.", depot.manifest_id, depot.depot_id);
                    FetchedManifest { manifest: old.clone(), bytes: None, auth_token: None }
                }
                _ => {
                    let connection = cancellable(ctx, cdn.get()).await?;
                    let client = connection.fetcher.read().await;
                    cancellable(ctx, self.fetch_manifest(&client.cdn, &client.pool, Some(&connection.host), depot))
                        .await?
                }
            };
            let fetched = if !request.validate && installed == Some(depot.manifest_id) {
                match keep_if_present(dir.clone(), depot, fetched).await? {
                    Ok(()) => {
                        debug!("depot {} is up to date", depot.depot_id);
                        continue;
                    }
                    Err(fetched) => {
                        // Check availability before marking a known repair as unfinished.
                        cancellable(ctx, cdn.get()).await?;
                        fetched
                    }
                }
            } else {
                fetched
            };
            let old = old.filter(|_| installed != Some(depot.manifest_id));
            work.push((depot, fetched, old));
        }

        let grand_total: u64 = work.iter().map(|(_, fetched, _)| manifest_size(&fetched.manifest)).sum();
        let label = format!("app {}", request.app_id);
        ctx.report(ProgressEvent::Started { label: label.clone(), total_bytes: grand_total });
        let mut done = 0;
        for (depot, fetched, old) in work {
            info!("Processing depot {} (manifest {})", depot.depot_id, depot.manifest_id);
            // Depots run in sequence. A validation with a local manifest can still finish without a CDN.
            if let Some(Ok(connection)) = cdn.connection.get() {
                connection.fetcher.write().await.cdn_auth_token = fetched.auth_token.clone();
            }
            // Marked as unfinished right before its files change, like DepotDownloader.
            store.installed_manifest_ids.insert(depot.depot_id, INVALID_MANIFEST_ID);
            save(&store);
            let stats = self
                .run_depot_job(
                    depot,
                    &fetched,
                    old.as_ref(),
                    dir,
                    ctx,
                    JobFetcher::Server(cdn.clone()),
                    (done, grand_total),
                    true,
                )
                .await?;
            debug!(
                "depot {}: {} files written, {} kept, {} removed",
                depot.depot_id, stats.files_completed, stats.files_skipped, stats.files_removed
            );
            done += manifest_size(&fetched.manifest);
            store.installed_manifest_ids.insert(depot.depot_id, depot.manifest_id);
            save(&store);
            if let Some(bytes) = &fetched.bytes
                && let Err(e) = store_cached_manifest(dir, depot.depot_id, depot.manifest_id, bytes)
            {
                warn!("cannot keep the manifest of depot {}: {e}", depot.depot_id);
            }
        }
        ctx.report(ProgressEvent::Finished { label });

        let mut depots: Vec<(u32, u64)> = plan.depots.iter().map(|d| (d.depot_id, d.manifest_id)).collect();
        depots.sort_unstable();
        Ok(AppInstall { build_id: (plan.build_id != 0).then_some(plan.build_id), depots })
    }
}

fn save(store: &DepotConfigStore) {
    if let Err(e) = store.save() {
        warn!("cannot save {}: {e}", store.path().display());
    }
}

/// Runs blocking file work (a stat per file of a server, reading and parsing a saved manifest) on the blocking
/// thread pool of the runtime.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, BackendError> {
    Ok(tokio::task::spawn_blocking(work).await.map_err(failed)??)
}

/// An installed depot with every file of `fetched` present needs no download: `Ok` after keeping the manifest for the
/// next update (one installed by DepotDownloader has none yet); otherwise the manifest comes back for the download.
async fn keep_if_present(
    dir: PathBuf,
    depot: &DepotPlan,
    fetched: FetchedManifest,
) -> Result<Result<(), FetchedManifest>, BackendError> {
    let (depot_id, manifest_id) = (depot.depot_id, depot.manifest_id);
    blocking(move || {
        if !files_present(&dir, &fetched.manifest.files) {
            return Ok(Err(fetched));
        }
        if let Some(bytes) = &fetched.bytes {
            let _ = store_cached_manifest(&dir, depot_id, manifest_id, bytes);
        }
        Ok(Ok(()))
    })
    .await
}

struct FetchedManifest {
    manifest: DepotManifest,
    /// Decompressed bytes as they came from the CDN, `None` when the manifest came from the local copy.
    bytes: Option<Vec<u8>>,
    auth_token: Option<String>,
}

/// One depot to download.
#[derive(Debug, Clone)]
pub(crate) struct DepotPlan {
    pub depot_id: u32,
    pub manifest_id: u64,
    pub key: DepotKey,
    /// App whose manifest request code and CDN token the depot uses (`DepotDownloadInfo.AppId`).
    pub containing_app: u32,
    /// Branch the manifest belongs to (`None` for workshop items).
    pub branch: Option<String>,
}

/// What an app download fetches.
#[derive(Debug, Clone)]
pub(crate) struct AppPlan {
    /// Build of the requested branch in the app info the download uses, 0 when unknown.
    pub build_id: u32,
    pub depots: Vec<DepotPlan>,
}

/// Picks the depots and their manifests (`DownloadAppAsync` and `GetDepotInfo` of the DepotDownloader fork):
/// a depot without a manifest in the branch falls back to `public`, then is skipped; a depot whose key Steam
/// refuses is skipped; no depot left is an error.
pub(crate) async fn plan_app_download(
    cm: &dyn SteamCm,
    request: &AppRequest,
    filter: &DepotFilter,
) -> Result<AppPlan, BackendError> {
    let app_id = request.app_id;
    let info = cm
        .app_info(app_id)
        .await
        .map_err(from_cm)?
        .ok_or_else(|| failed(format!("Steam has no app info for app {app_id}")))?;
    info!("Using app branch: '{}'.", request.branch);
    let selected = info.select_depots(filter);
    if selected.is_empty() {
        return Err(failed(format!("Couldn't find any depots to download for app {app_id}")));
    }

    let mut other_apps: HashMap<u32, Option<AppInfo>> = HashMap::new();
    let mut depots = Vec::new();
    for depot_id in selected {
        let mut branch = request.branch.clone();
        let mut manifest = resolve_manifest(cm, &info, depot_id, &branch, &mut other_apps).await?;
        if manifest.is_none() && !branch.eq_ignore_ascii_case(DEFAULT_BRANCH) {
            warn!("Depot {depot_id} does not have branch named \"{branch}\". Trying {DEFAULT_BRANCH} branch.");
            branch = DEFAULT_BRANCH.to_string();
            manifest = resolve_manifest(cm, &info, depot_id, &branch, &mut other_apps).await?;
        }
        let Some(manifest_id) = manifest else {
            warn!("Depot {depot_id} missing public subsection or manifest section.");
            continue;
        };
        let key = match cm.depot_key(depot_id, app_id).await {
            Ok(key) => key,
            Err(CmError::Refused { reason, .. }) => {
                warn!("No valid depot key for {depot_id}, unable to download: {reason}");
                continue;
            }
            Err(e) => return Err(from_cm(e)),
        };
        depots.push(DepotPlan {
            depot_id,
            manifest_id,
            key,
            containing_app: info.containing_app(depot_id),
            branch: Some(branch),
        });
    }
    if depots.is_empty() {
        return Err(failed(format!("no depot of app {app_id} can be downloaded")));
    }
    Ok(AppPlan { build_id: info.build_id(&request.branch), depots })
}

/// `GetSteam3DepotManifest`, following `depotfromapp` to the app that holds the manifests.
async fn resolve_manifest(
    cm: &dyn SteamCm,
    info: &AppInfo,
    depot_id: u32,
    branch: &str,
    other_apps: &mut HashMap<u32, Option<AppInfo>>,
) -> Result<Option<u64>, BackendError> {
    let mut app = info.app_id();
    for _ in 0..4 {
        let lookup = if app == info.app_id() {
            info.depot_manifest(depot_id, branch)
        } else {
            other_apps
                .get(&app)
                .and_then(Option::as_ref)
                .map_or(ManifestLookup::Missing, |other| other.depot_manifest(depot_id, branch))
        };
        match lookup {
            ManifestLookup::Found(manifest) => return Ok(Some(manifest)),
            ManifestLookup::Missing => return Ok(None),
            ManifestLookup::FromApp(other) => {
                if let std::collections::hash_map::Entry::Vacant(entry) = other_apps.entry(other) {
                    entry.insert(cm.app_info(other).await.map_err(from_cm)?);
                }
                app = other;
            }
        }
    }
    Ok(None)
}

/// Sum of the file sizes of a manifest.
fn manifest_size(manifest: &DepotManifest) -> u64 {
    manifest.files.iter().map(|f| f.size).sum()
}

/// Every regular file of the manifest is there with its size (the check DepotDownloader makes for files that
/// did not change).
pub(crate) fn files_present(dir: &Path, files: &[ManifestFile]) -> bool {
    files.iter().all(|file| {
        let flags = DepotFileFlags::from_bits_retain(file.flags);
        if flags.is_directory() || flags.is_symlink() || file.link_target.is_some() {
            return true;
        }
        std::fs::metadata(dir.join(file.normalized_path())).is_ok_and(|m| m.is_file() && m.len() == file.size)
    })
}

/// `<install dir>/.DepotDownloader/manifests/<depot>_<manifest>.manifest`.
pub fn manifest_cache_path(dir: &Path, depot_id: u32, manifest_id: u64) -> PathBuf {
    dir.join(CONFIG_DIR).join(MANIFEST_CACHE_DIR).join(format!("{depot_id}_{manifest_id}.manifest"))
}

fn load_cached_manifest(dir: &Path, depot_id: u32, manifest_id: u64, key: &DepotKey) -> Option<DepotManifest> {
    let bytes = std::fs::read(manifest_cache_path(dir, depot_id, manifest_id)).ok()?;
    match parse_manifest(&bytes, key) {
        Ok(manifest) => Some(manifest),
        Err(e) => {
            debug!("saved manifest of depot {depot_id} is unusable: {e}");
            None
        }
    }
}

/// The kept manifest of the depot in `dir`, whatever its id (an item folder keeps only the installed one), with that
/// id; `None` when there is none or it cannot be read.
fn load_installed_manifest(dir: &Path, depot_id: u32, key: &DepotKey) -> Option<(u64, DepotManifest)> {
    let id = kept_manifest_id(dir, depot_id)?;
    load_cached_manifest(dir, depot_id, id, key).map(|manifest| (id, manifest))
}

/// The id of the manifest kept for `depot_id` in `dir`.
fn kept_manifest_id(dir: &Path, depot_id: u32) -> Option<u64> {
    let prefix = format!("{depot_id}_");
    std::fs::read_dir(dir.join(CONFIG_DIR).join(MANIFEST_CACHE_DIR)).ok()?.filter_map(Result::ok).find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.strip_prefix(&prefix)?.strip_suffix(".manifest")?.parse::<u64>().ok()
    })
}

/// Keeps the decompressed manifest of an installed depot (for the next update: unchanged depots need no
/// download, files that left the depot are deleted) and deletes older ones of the same depot.
pub(crate) fn store_cached_manifest(dir: &Path, depot_id: u32, manifest_id: u64, bytes: &[u8]) -> std::io::Result<()> {
    let path = manifest_cache_path(dir, depot_id, manifest_id);
    let folder = path.parent().expect("manifest path has a folder");
    std::fs::create_dir_all(folder)?;
    std::fs::write(&path, bytes)?;
    let prefix = format!("{depot_id}_");
    for entry in std::fs::read_dir(folder)?.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".manifest") && entry.path() != path {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn parse_manifest(bytes: &[u8], key: &DepotKey) -> Result<DepotManifest, BackendError> {
    let mut manifest = DepotManifest::parse(bytes).map_err(failed)?;
    if manifest.filenames_encrypted {
        manifest.decrypt_filenames(key).map_err(failed)?;
    }
    Ok(manifest)
}

/// Chunk layout of each file of the installed manifest, for reusing unchanged chunks (as steamroom's CLI does).
fn old_file_layouts(old: &DepotManifest) -> HashMap<String, Vec<OldChunkLoc>> {
    let mut map = HashMap::with_capacity(old.files.len());
    for file in old.files.iter().filter(|f| !f.chunks.is_empty()) {
        let mut running = 0u64;
        let locs = file
            .chunks
            .iter()
            .map(|chunk| {
                let offset = chunk.offset.unwrap_or(running);
                running = offset + u64::from(chunk.uncompressed_size);
                OldChunkLoc { id: chunk.id.clone(), offset, size: chunk.uncompressed_size }
            })
            .collect();
        map.insert(file.normalized_path(), locs);
    }
    map
}

/// Manifests come from the CDN as a zip archive with one entry.
fn unzip_manifest(data: &[u8]) -> Result<Vec<u8>, BackendError> {
    if !data.starts_with(b"PK") {
        return Ok(data.to_vec());
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(failed)?;
    if archive.is_empty() {
        return Err(failed("empty manifest archive"));
    }
    let mut buf = Vec::new();
    archive.by_index(0).map_err(failed)?.read_to_end(&mut buf)?;
    Ok(buf)
}

#[async_trait]
impl ContentBackend for SteamroomBackend {
    fn kind(&self) -> BackendKind {
        KIND
    }

    async fn download_workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &Path,
        ctx: &JobContext,
    ) -> Result<UgcInstall, BackendError> {
        self.workshop_item(item, dir, ctx).await
    }

    async fn download_app(&self, request: &AppRequest, ctx: &JobContext) -> Result<AppInstall, BackendError> {
        self.app(request, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_info::tests::{redist_info, server_info};
    use crate::cm::fake::FakeCm;

    fn request(branch: &str) -> AppRequest {
        AppRequest { app_id: 443_030, branch: branch.into(), install_dir: "unused".into(), validate: false }
    }

    fn fake_with_apps() -> FakeCm {
        let cm = FakeCm::online();
        cm.apps.lock().unwrap().insert(443_030, Ok(server_info()));
        cm.apps.lock().unwrap().insert(228_980, Ok(redist_info()));
        cm
    }

    /// A CDN that never answers.
    struct Hanging;

    impl ChunkFetcher for Hanging {
        async fn fetch_chunk(&self, _depot_id: DepotId, _chunk_id: &ChunkId) -> Result<bytes::Bytes, BoxError> {
            std::future::pending().await
        }
    }

    #[test]
    fn progress_moves_with_every_chunk_not_only_per_file() {
        let mut bytes = DepotBytes::default();
        let started = DownloadEvent::FileStarted { filename: "Mod.pak".into() };
        assert_eq!(bytes.on_event(&started), None);
        assert_eq!(bytes.on_event(&DownloadEvent::ChunkCompleted { bytes: 100 }), Some(100));
        assert_eq!(bytes.on_event(&DownloadEvent::ChunkCompleted { bytes: 50 }), Some(150));
        // The file is done: the job's own count takes over (it holds skipped files too).
        let done = DownloadEvent::DepotProgress { completed_bytes: 400, total_bytes: 1000 };
        assert_eq!(bytes.on_event(&done), Some(400));
        assert_eq!(bytes.on_event(&DownloadEvent::FileStarted { filename: "Other.pak".into() }), None);
        assert_eq!(bytes.on_event(&DownloadEvent::ChunkCompleted { bytes: 10 }), Some(410));
    }

    /// Counts the chunks it was asked for.
    #[derive(Default)]
    struct Counting(std::sync::atomic::AtomicUsize);

    impl ChunkFetcher for Counting {
        async fn fetch_chunk(&self, _depot_id: DepotId, _chunk_id: &ChunkId) -> Result<bytes::Bytes, BoxError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(bytes::Bytes::from_static(b"chunk"))
        }
    }

    #[tokio::test]
    async fn a_held_back_count_is_sent_although_no_further_chunk_comes() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let every = std::time::Duration::from_millis(50);
        let _forward =
            AbortOnDrop(tokio::spawn(forward_progress(rx, every, move |done| sink.lock().unwrap().push(done))));
        tx.send(DownloadEvent::ChunkCompleted { bytes: 10 }).unwrap();
        tx.send(DownloadEvent::ChunkCompleted { bytes: 5 }).unwrap();
        // The channel stays open (the next chunk stalls): the second count still arrives.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(*seen.lock().unwrap(), vec![10, 15]);
    }

    #[tokio::test]
    async fn a_dropped_job_reports_nothing_more() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let forward = AbortOnDrop(tokio::spawn(forward_progress(rx, std::time::Duration::ZERO, move |done| {
            sink.lock().unwrap().push(done)
        })));
        drop(forward);
        tokio::task::yield_now().await;
        // A chunk task of the job still sends: nobody reports it.
        let _ = tx.send(DownloadEvent::ChunkCompleted { bytes: 10 });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_ended_attempt_stops_its_chunks_but_not_the_operation() {
        let operation = CancellationToken::new();
        let attempt = operation.child_token();
        let fetcher = CancellableFetcher {
            inner: Counting::default(),
            cancel: attempt.clone(),
            on_fetched: Box::new(|_| {}),
            limit: None,
        };
        {
            let _stop_chunks = attempt.drop_guard();
            assert!(fetcher.fetch_chunk(DepotId(1), &ChunkId([1; 20])).await.is_ok());
        }
        // The attempt failed or returned: its detached chunk tasks get no more chunks...
        assert!(fetcher.fetch_chunk(DepotId(1), &ChunkId([2; 20])).await.is_err());
        assert_eq!(fetcher.inner.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        // ...while the operation (the fallback, the other mods) goes on.
        assert!(!operation.is_cancelled());
    }

    #[tokio::test]
    async fn fetched_chunks_are_counted_for_the_speed() {
        let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sink = seen.clone();
        let fetcher = CancellableFetcher {
            inner: Counting::default(),
            cancel: CancellationToken::new(),
            on_fetched: Box::new(move |bytes| {
                sink.fetch_add(bytes, std::sync::atomic::Ordering::SeqCst);
            }),
            limit: None,
        };
        fetcher.fetch_chunk(DepotId(1), &ChunkId([1; 20])).await.unwrap();
        assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), b"chunk".len() as u64);
    }

    #[tokio::test]
    async fn after_a_cancel_the_cdn_is_not_asked() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let fetcher =
            CancellableFetcher { inner: Counting::default(), cancel, on_fetched: Box::new(|_| {}), limit: None };
        assert!(fetcher.fetch_chunk(DepotId(1), &ChunkId([1; 20])).await.is_err());
        assert_eq!(fetcher.inner.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// Counts the chunk requests that run at the same time.
    #[derive(Default)]
    struct Concurrent {
        now: std::sync::atomic::AtomicUsize,
        peak: std::sync::atomic::AtomicUsize,
    }

    /// A handle on one shared [`Concurrent`].
    struct Shared(Arc<Concurrent>);

    impl ChunkFetcher for Shared {
        async fn fetch_chunk(&self, _depot_id: DepotId, _chunk_id: &ChunkId) -> Result<bytes::Bytes, BoxError> {
            use std::sync::atomic::Ordering::SeqCst;
            let now = self.0.now.fetch_add(1, SeqCst) + 1;
            self.0.peak.fetch_max(now, SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            self.0.now.fetch_sub(1, SeqCst);
            Ok(bytes::Bytes::from_static(b"chunk"))
        }
    }

    // Each item got a fixed share of the slots (2 of 8 for 4 items), also the big one left alone at the end. The
    // items now share one limit: together never more than it, alone all of it.
    #[tokio::test]
    async fn the_items_share_one_limit_of_chunk_requests() {
        let limit = crate::backend::ChunkLimit::new(3);
        let counter = Arc::new(Concurrent::default());
        let fetchers: Vec<Arc<CancellableFetcher<Shared>>> = (0..4)
            .map(|_| {
                Arc::new(CancellableFetcher {
                    inner: Shared(counter.clone()),
                    cancel: CancellationToken::new(),
                    on_fetched: Box::new(|_| {}),
                    limit: Some(limit.permits.clone()),
                })
            })
            .collect();
        let mut chunks = tokio::task::JoinSet::new();
        for (i, fetcher) in fetchers.iter().cycle().take(24).enumerate() {
            let fetcher = fetcher.clone();
            chunks.spawn(async move { fetcher.fetch_chunk(DepotId(1), &ChunkId([i as u8; 20])).await });
        }
        while let Some(result) = chunks.join_next().await {
            assert!(result.unwrap().is_ok());
        }
        assert_eq!(counter.peak.load(std::sync::atomic::Ordering::SeqCst), 3, "all of the limit, never more");
        assert_eq!(limit.permits.available_permits(), 3, "every request gave its permit back");
    }

    #[tokio::test]
    async fn a_cancel_ends_a_request_waiting_for_the_limit() {
        let limit = crate::backend::ChunkLimit::new(1);
        let _taken = limit.permits.clone().acquire_owned().await.unwrap();
        let cancel = CancellationToken::new();
        let fetcher = Arc::new(CancellableFetcher {
            inner: Counting::default(),
            cancel: cancel.clone(),
            on_fetched: Box::new(|_| {}),
            limit: Some(limit.permits.clone()),
        });
        let waiting = {
            let fetcher = fetcher.clone();
            tokio::spawn(async move { fetcher.fetch_chunk(DepotId(1), &ChunkId([1; 20])).await })
        };
        tokio::task::yield_now().await;
        cancel.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), waiting).await.unwrap().unwrap();
        assert!(result.is_err());
        assert_eq!(fetcher.inner.0.load(std::sync::atomic::Ordering::SeqCst), 0, "the CDN was not asked");
    }

    #[tokio::test]
    async fn a_cancel_ends_a_stalled_preparation() {
        let ctx = JobContext::new(CancellationToken::new());
        let cancel = ctx.cancel.clone();
        let stalled = std::future::pending::<Result<(), BackendError>>();
        let run = tokio::spawn(async move { cancellable(&ctx, stalled).await });
        tokio::task::yield_now().await;
        cancel.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), run).await.unwrap().unwrap();
        assert!(matches!(result, Err(BackendError::Cancelled)));
    }

    #[tokio::test]
    async fn a_cancel_ends_chunks_that_are_still_fetched() {
        let cancel = CancellationToken::new();
        let fetcher = Arc::new(CancellableFetcher {
            inner: Hanging,
            cancel: cancel.clone(),
            on_fetched: Box::new(|_| {}),
            limit: None,
        });
        let pending = {
            let fetcher = fetcher.clone();
            tokio::spawn(async move { fetcher.fetch_chunk(DepotId(1), &ChunkId([1; 20])).await })
        };
        tokio::task::yield_now().await;
        cancel.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), pending).await.unwrap().unwrap();
        assert!(result.is_err());
        // A chunk asked for after the cancel does not start.
        assert!(fetcher.fetch_chunk(DepotId(1), &ChunkId([2; 20])).await.is_err());
    }

    #[tokio::test]
    async fn plans_the_windows_depots_of_the_branch() {
        let cm = fake_with_apps();
        let plan = plan_app_download(&cm, &request("public"), &DepotFilter::windows()).await.unwrap();
        assert_eq!(plan.build_id, 20_512_345);
        let depots: Vec<(u32, u64, u32)> =
            plan.depots.iter().map(|d| (d.depot_id, d.manifest_id, d.containing_app)).collect();
        assert_eq!(
            depots,
            [
                (228_989, 3_514_306_556_860_204_959, 228_980),
                (443_031, 4_096_371_402_424_113_497, 443_030),
                (443_037, 1_111, 443_030)
            ]
        );
        assert_eq!(plan.depots[1].key.0, [443_031u32 as u8; 32]);
        assert_eq!(plan.depots[1].branch.as_deref(), Some("public"));
        assert_eq!(*cm.app_calls.lock().unwrap(), [443_030, 228_980], "the redist app is asked once");
    }

    #[tokio::test]
    async fn unknown_branch_falls_back_to_public_and_refused_keys_are_skipped() {
        let cm = fake_with_apps();
        cm.denied_depots.lock().unwrap().push(228_989);
        let plan = plan_app_download(&cm, &request("testlive"), &DepotFilter::windows()).await.unwrap();
        assert_eq!(plan.build_id, 20_600_000, "the build of the requested branch");
        assert_eq!(plan.depots.iter().map(|d| d.depot_id).collect::<Vec<_>>(), [443_031, 443_037]);
        assert!(plan.depots.iter().all(|d| d.branch.as_deref() == Some("public")));
    }

    #[tokio::test]
    async fn plan_errors() {
        let cm = FakeCm::online();
        let err = plan_app_download(&cm, &request("public"), &DepotFilter::windows()).await.unwrap_err();
        assert_eq!(err.to_string(), "steamroom failed: Steam has no app info for app 443030");

        let linux_only = r#""appinfo" { "depots" { "1" { "config" { "oslist" "linux" } "manifests" { "public" { "gid" "5" } } } } }"#;
        cm.apps.lock().unwrap().insert(443_030, Ok(AppInfo::parse(443_030, linux_only.as_bytes()).unwrap()));
        let err = plan_app_download(&cm, &request("public"), &DepotFilter::windows()).await.unwrap_err();
        assert_eq!(err.to_string(), "steamroom failed: Couldn't find any depots to download for app 443030");

        let cm = fake_with_apps();
        cm.denied_depots.lock().unwrap().extend([228_989, 443_031, 443_037]);
        let err = plan_app_download(&cm, &request("public"), &DepotFilter::windows()).await.unwrap_err();
        assert_eq!(err.to_string(), "steamroom failed: no depot of app 443030 can be downloaded");

        let offline = FakeCm::offline();
        assert!(matches!(
            plan_app_download(&offline, &request("public"), &DepotFilter::windows()).await,
            Err(BackendError::Unavailable { .. })
        ));
    }

    #[test]
    fn an_item_folder_knows_its_installed_manifest() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(kept_manifest_id(dir.path(), 440_900), None);
        store_cached_manifest(dir.path(), 440_900, 5, b"first").unwrap();
        assert_eq!(kept_manifest_id(dir.path(), 440_900), Some(5));
        store_cached_manifest(dir.path(), 440_900, 6, b"update").unwrap();
        assert_eq!(kept_manifest_id(dir.path(), 440_900), Some(6), "the older manifest is gone");
        assert_eq!(kept_manifest_id(dir.path(), 443_030), None);
        // The folder of the files (*.pak / IoStore) gets no extra file: the manifest sits in a sub folder.
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|e| e.unwrap().file_type().unwrap().is_dir()));
    }

    #[test]
    fn manifest_cache_keeps_one_per_depot() {
        let dir = tempfile::tempdir().unwrap();
        store_cached_manifest(dir.path(), 443_031, 1, b"one").unwrap();
        store_cached_manifest(dir.path(), 228_989, 7, b"redist").unwrap();
        store_cached_manifest(dir.path(), 443_031, 2, b"two").unwrap();
        assert_eq!(
            manifest_cache_path(dir.path(), 443_031, 2),
            dir.path().join(".DepotDownloader").join("manifests").join("443031_2.manifest")
        );
        assert!(!manifest_cache_path(dir.path(), 443_031, 1).exists());
        assert!(manifest_cache_path(dir.path(), 443_031, 2).exists());
        assert!(manifest_cache_path(dir.path(), 228_989, 7).exists());
        // Not a manifest: unusable, the depot is downloaded again.
        assert!(load_cached_manifest(dir.path(), 443_031, 2, &DepotKey([0; 32])).is_none());
    }

    #[tokio::test]
    async fn verification_only_needs_the_cdn_for_missing_files_or_manifests() {
        use prost::Message;
        use steamroom::generated::{ContentManifestPayload, content_manifest_payload::FileMapping};

        let dir = tempfile::tempdir().unwrap();
        let mut request = request("public");
        request.install_dir = dir.path().to_owned();
        let plan = plan_app_download(&fake_with_apps(), &request, &DepotFilter::windows()).await.unwrap();
        let mut store = DepotConfigStore::load(dir.path().join(CONFIG_DIR).join(DEPOT_CONFIG));
        let payload = ContentManifestPayload {
            mappings: vec![FileMapping {
                filename: Some("Server.exe".into()),
                size: Some(3),
                // SHA-1 of "abc".
                sha_content: Some(vec![
                    0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c,
                    0x9c, 0xd0, 0xd8, 0x9d,
                ]),
                ..Default::default()
            }],
        }
        .encode_to_vec();
        let mut bytes = 0x1B81_B817_u32.to_le_bytes().to_vec();
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
        for depot in &plan.depots {
            store.installed_manifest_ids.insert(depot.depot_id, depot.manifest_id);
            store_cached_manifest(dir.path(), depot.depot_id, depot.manifest_id, &bytes).unwrap();
        }
        store.save().unwrap();
        let backend = SteamroomBackend::new();
        let ctx = JobContext::new(CancellationToken::new());
        let cdn = Arc::new(AppCdn {
            session: backend.session.clone(),
            connection: tokio::sync::OnceCell::new_with(Some(Err(failed("CDN offline")))),
        });
        let run = || backend.install_plan(&request, &ctx, plan.clone(), cdn.clone());
        let file = dir.path().join("Server.exe");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(run().await.unwrap().build_id, Some(plan.build_id));
        let validate = AppRequest { validate: true, ..request.clone() };
        assert_eq!(
            backend.install_plan(&validate, &ctx, plan.clone(), cdn.clone()).await.unwrap().build_id,
            Some(plan.build_id)
        );
        std::fs::write(&file, b"x").unwrap();
        assert!(run().await.unwrap_err().to_string().contains("CDN offline"));
        std::fs::write(&file, b"abc").unwrap();
        let depot = &plan.depots[0];
        std::fs::remove_file(manifest_cache_path(dir.path(), depot.depot_id, depot.manifest_id)).unwrap();
        assert!(run().await.unwrap_err().to_string().contains("CDN offline"));
    }

    #[tokio::test]
    async fn an_installed_depot_is_checked_on_the_blocking_pool() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("ConanSandbox")).unwrap();
        std::fs::write(dir.path().join("ConanSandbox/Server.exe"), b"12345").unwrap();
        let depot = DepotPlan {
            depot_id: 443_031,
            manifest_id: 9,
            key: DepotKey([0; 32]),
            containing_app: 443_030,
            branch: None,
        };
        let fetched = |size| FetchedManifest {
            manifest: DepotManifest::new(vec![ManifestFile::new("ConanSandbox\\Server.exe".into(), size)]),
            bytes: Some(b"manifest".to_vec()),
            auth_token: None,
        };
        assert!(keep_if_present(dir.path().to_path_buf(), &depot, fetched(5)).await.unwrap().is_ok());
        assert!(manifest_cache_path(dir.path(), 443_031, 9).is_file(), "the manifest is kept for the next update");
        let back = keep_if_present(dir.path().to_path_buf(), &depot, fetched(6)).await.unwrap().unwrap_err();
        assert_eq!(back.manifest.files.len(), 1, "the manifest comes back for the download");
    }

    #[test]
    fn present_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("ConanSandbox/Binaries")).unwrap();
        std::fs::write(dir.path().join("ConanSandbox/Binaries/Server.exe"), b"12345").unwrap();
        let exe = ManifestFile::new("ConanSandbox\\Binaries\\Server.exe".into(), 5);
        let mut folder = ManifestFile::new("ConanSandbox\\Content".into(), 0);
        folder.flags = DepotFileFlags::DIRECTORY.bits();
        assert!(files_present(dir.path(), &[exe.clone(), folder]));
        let wrong_size = ManifestFile::new("ConanSandbox\\Binaries\\Server.exe".into(), 6);
        assert!(!files_present(dir.path(), &[wrong_size]));
        let missing = ManifestFile::new("ConanSandbox\\Binaries\\Other.dll".into(), 1);
        assert!(!files_present(dir.path(), &[exe, missing]));
    }
}
