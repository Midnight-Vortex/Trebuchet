//! Primary backend: the `steamroom` crates, inside the process, with an anonymous login
//! (the C# Trebuchet logs on anonymously too).

use crate::backend::{
    AppInstall, AppRequest, BackendError, BackendKind, ContentBackend, JobContext, ProgressEvent, UgcInstall,
    WorkshopItem,
};
use async_trait::async_trait;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use steamroom::cdn::{CdnClient, CdnServerPool};
use steamroom::client::{LoggedIn, SteamClient};
use steamroom::depot::manifest::DepotManifest;
use steamroom::depot::{AppId, CellId, DepotId, ManifestId};
use steamroom_client::download::{CdnChunkFetcher, DepotJob};
use steamroom_client::event::DownloadEvent;
use steamroom_client::login::LoginBuilder;
use tokio::sync::Mutex;
use tracing::{debug, info};

const KIND: BackendKind = BackendKind::Steamroom;

fn failed(e: impl std::fmt::Display) -> BackendError {
    BackendError::failed(KIND, e)
}

/// Keeps one logged-in connection and opens a new one after an error.
pub struct SteamroomBackend {
    client: Mutex<Option<Arc<SteamClient<LoggedIn>>>>,
}

impl Default for SteamroomBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SteamroomBackend {
    pub fn new() -> Self {
        Self { client: Mutex::new(None) }
    }

    async fn client(&self) -> Result<Arc<SteamClient<LoggedIn>>, BackendError> {
        let mut guard = self.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(client.clone());
        }
        info!("connecting to Steam (anonymous)");
        let client = LoginBuilder::new()
            .device_name("trebuchet")
            .anonymous()
            .login()
            .await
            .map_err(|e| BackendError::unavailable(KIND, format!("Steam login failed: {e}")))?;
        let client = Arc::new(client);
        *guard = Some(client.clone());
        Ok(client)
    }

    /// Drops the connection, so the next job connects again.
    async fn reset(&self) {
        *self.client.lock().await = None;
    }

    async fn workshop_item(
        &self,
        item: &WorkshopItem,
        dir: &Path,
        ctx: &JobContext,
    ) -> Result<UgcInstall, BackendError> {
        let client = self.client().await?;

        let request = steamroom::generated::CPublishedFileGetDetailsRequest {
            publishedfileids: vec![item.published_file_id],
            ..Default::default()
        };
        let response = client
            .call_service_method("PublishedFile.GetDetails#1", &prost::Message::encode_to_vec(&request))
            .await
            .map_err(failed)?;
        let details: steamroom::generated::CPublishedFileGetDetailsResponse = response.decode().map_err(failed)?;
        let details = details
            .publishedfiledetails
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
        let (app_id, depot_id) = (AppId(app), DepotId(app));
        let title = details.title.unwrap_or_default();
        debug!("workshop item {} \"{title}\": manifest {manifest_id}", item.published_file_id);

        let depot_key = client.get_depot_decryption_key(depot_id, app_id).await.map_err(failed)?;
        let servers = client.get_cdn_servers(CellId(0), Some(5)).await.map_err(failed)?;
        if servers.is_empty() {
            return Err(failed("Steam returned no CDN servers"));
        }
        let pool = CdnServerPool::new(servers);
        let cdn = CdnClient::new().map_err(failed)?;
        let request_code = client
            .get_manifest_request_code(app_id, depot_id, ManifestId(manifest_id), None, None)
            .await
            .map_err(failed)?
            .unwrap_or(0);
        let data = cdn
            .download_manifest_pooled(&pool, depot_id, ManifestId(manifest_id), request_code, None)
            .await
            .map_err(failed)?;
        let mut manifest = DepotManifest::parse(&unzip_manifest(&data)?).map_err(failed)?;
        if manifest.filenames_encrypted {
            manifest.decrypt_filenames(&depot_key).map_err(failed)?;
        }

        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
        let job = DepotJob::builder()
            .depot_id(depot_id)
            .depot_key(depot_key)
            .install_dir(dir.to_path_buf())
            .max_downloads(ctx.max_downloads.max(1))
            // Files that already match the manifest are kept: an update only fetches what changed.
            .verify(true)
            .event_sender(event_tx)
            .build()
            .map_err(failed)?;

        let label = if title.is_empty() { item.published_file_id.to_string() } else { title };
        let progress_ctx = ctx.clone();
        let progress_label = label.clone();
        let forward = tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                match event {
                    DownloadEvent::DownloadStarted { total_bytes, .. } => {
                        progress_ctx.report(ProgressEvent::Started { label: progress_label.clone(), total_bytes })
                    }
                    DownloadEvent::DepotProgress { completed_bytes, total_bytes } => {
                        progress_ctx.report(ProgressEvent::Bytes { done: completed_bytes, total: total_bytes })
                    }
                    _ => {}
                }
            }
        });

        let fetcher = Arc::new(CdnChunkFetcher::new(cdn, pool, None));
        let result = {
            let download = job.download(&manifest, fetcher);
            tokio::pin!(download);
            tokio::select! {
                result = &mut download => Some(result),
                _ = ctx.cancel.cancelled() => None,
            }
        };
        let _ = forward.await;
        match result {
            None => Err(BackendError::Cancelled),
            Some(Err(e)) => Err(failed(e)),
            Some(Ok(stats)) => {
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
        }
    }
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
        let result = self.workshop_item(item, dir, ctx).await;
        if matches!(result, Err(BackendError::Failed { .. })) {
            // The connection may be the cause; never reuse it after a failure.
            self.reset().await;
        }
        result
    }

    async fn download_app(&self, request: &AppRequest, _ctx: &JobContext) -> Result<AppInstall, BackendError> {
        // TODO(phase 2, docs/rust-port/PLAN.md): PICS app info -> depots of the branch -> DepotJob per depot,
        // build ID from the branch. Until then the server comes from DepotDownloader through the fallback.
        Err(BackendError::unavailable(
            KIND,
            format!("installing app {} through steamroom is not implemented yet", request.app_id),
        ))
    }
}
