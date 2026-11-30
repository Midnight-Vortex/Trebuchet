//! The steamroom connection to Steam, shared by the downloads and the other requests (the single
//! `Steam3Session` of the C# version).
//!
//! steamroom reads the answer of a request from the connection itself, so two requests at the same time would
//! take each other's answers: every request holds a lock for its duration. The downloads only hold it for their
//! requests (keys, manifest codes), never while they fetch from the CDN. The anonymous login happens on first use;
//! after a broken connection or a request without answer the connection is dropped and the request is tried once
//! more on a new one.

use crate::app_info::AppInfo;
use crate::cm::{ChangeLog, CmError, SteamCm, change_history_request, details_request};
use async_trait::async_trait;
use prost::Message;
use std::future::Future;
use std::time::Duration;
use steamroom::apps::AccessToken;
use steamroom::cdn::CdnServer;
use steamroom::client::{LoggedIn, SteamClient};
use steamroom::depot::{AppId, CellId, DepotId, DepotKey, ManifestId};
use steamroom::error::{ConnectionError, Error as SteamroomError};
use steamroom::generated::{CPublishedFileQueryFilesRequest, CPublishedFileQueryFilesResponse, PublishedFileDetails};
use steamroom_client::login::LoginBuilder;
use tokio::sync::{Mutex, watch};
use tracing::{debug, info, warn};

/// Time Steam gets to answer one request (SteamKit's jobs time out too).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Time the anonymous login may take.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(60);

/// One anonymous steamroom connection, connected on first use and rebuilt after an error.
pub struct SteamroomSession {
    client: Mutex<Option<SteamClient<LoggedIn>>>,
    connected: watch::Sender<bool>,
    request_timeout: Duration,
}

impl Default for SteamroomSession {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SteamroomSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamroomSession").field("connected", &*self.connected.borrow()).finish_non_exhaustive()
    }
}

/// Whether Steam answered (then the connection is fine) or the connection itself failed.
fn classify(request: &str, error: SteamroomError) -> (CmError, bool) {
    let answered = matches!(
        &error,
        SteamroomError::Connection(
            ConnectionError::ServiceMethodFailed(_)
                | ConnectionError::DepotAccessDenied(_)
                | ConnectionError::MissingField(_)
        ) | SteamroomError::ProtobufDecode(_)
    );
    let reason = error.to_string();
    if answered {
        (CmError::Refused { request: request.to_string(), reason }, false)
    } else {
        (CmError::Failed { request: request.to_string(), reason }, true)
    }
}

impl SteamroomSession {
    /// Not connected yet; the first request logs on anonymously (`ContentDownloader.InitializeSteam3`).
    pub fn new() -> Self {
        Self { client: Mutex::new(None), connected: watch::channel(false).0, request_timeout: REQUEST_TIMEOUT }
    }

    /// `true` while logged on, `false` after a disconnect (`Steam.Connected`/`Steam.Disconnected` events).
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.connected.subscribe()
    }

    async fn login() -> Result<SteamClient<LoggedIn>, CmError> {
        info!("connecting to Steam (anonymous)");
        let login = LoginBuilder::new().device_name("trebuchet").anonymous().login();
        match tokio::time::timeout(LOGIN_TIMEOUT, login).await {
            Ok(Ok(client)) => Ok(client),
            Ok(Err(e)) => Err(CmError::NotConnected(format!("Steam login failed: {e}"))),
            Err(_) => Err(CmError::NotConnected("Steam login timed out".into())),
        }
    }

    /// Runs one request on the connection (see the module documentation). `make` is called again for the retry.
    pub(crate) async fn call<T, F, Fut>(&self, request: &str, make: F) -> Result<T, CmError>
    where
        F: Fn(SteamClient<LoggedIn>) -> Fut,
        Fut: Future<Output = Result<T, SteamroomError>>,
    {
        let mut guard = self.client.lock().await;
        let mut last = None;
        for attempt in 0..2 {
            let client = match guard.as_ref() {
                Some(client) => client.clone(),
                None => {
                    let client = Self::login().await?;
                    *guard = Some(client.clone());
                    self.connected.send_replace(true);
                    client
                }
            };
            let (error, reconnect) = match tokio::time::timeout(self.request_timeout, make(client)).await {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(e)) => classify(request, e),
                Err(_) => {
                    (CmError::Failed { request: request.to_string(), reason: "no answer from Steam".into() }, true)
                }
            };
            if !reconnect {
                return Err(error);
            }
            warn!("{error}; dropping the Steam connection");
            *guard = None;
            self.connected.send_replace(false);
            if attempt == 0 {
                debug!("retrying {request} on a new connection");
            }
            last = Some(error);
        }
        Err(last.unwrap_or_else(|| CmError::Failed { request: request.to_string(), reason: "unknown".into() }))
    }

    async fn service<Resp: Message + Default>(&self, method: &'static str, body: Vec<u8>) -> Result<Resp, CmError> {
        self.call(method, move |client| {
            let body = body.clone();
            async move { client.call_service_method(method, &body).await?.decode::<Resp>().map_err(Into::into) }
        })
        .await
    }

    /// CDN servers for downloads (cell 0, like the C# version).
    pub(crate) async fn cdn_servers(&self, max: u32) -> Result<Vec<CdnServer>, CmError> {
        self.call("CDN servers", move |client| async move { client.get_cdn_servers(CellId(0), Some(max)).await }).await
    }

    /// Manifest request code (0 when Steam has none, old manifests need none).
    pub(crate) async fn manifest_request_code(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
        branch: Option<String>,
    ) -> Result<u64, CmError> {
        self.call("manifest request code", move |client| {
            let branch = branch.clone();
            async move {
                client
                    .get_manifest_request_code(
                        AppId(app_id),
                        DepotId(depot_id),
                        ManifestId(manifest_id),
                        branch.as_deref(),
                        None,
                    )
                    .await
            }
        })
        .await
        .map(|code| code.unwrap_or(0))
    }

    /// CDN auth token of a depot on a host, `None` when Steam gives none (most depots need none).
    pub(crate) async fn cdn_auth_token(&self, app_id: u32, depot_id: u32, host: &str) -> Option<String> {
        let host = host.to_string();
        let token = self
            .call("CDN auth token", move |client| {
                let host = host.clone();
                async move { client.get_cdn_auth_token(AppId(app_id), DepotId(depot_id), &host).await }
            })
            .await;
        match token {
            Ok(token) => token.token,
            Err(e) => {
                debug!("no CDN auth token for depot {depot_id}: {e}");
                None
            }
        }
    }
}

#[async_trait]
impl SteamCm for SteamroomSession {
    fn is_connected(&self) -> bool {
        *self.connected.borrow()
    }

    async fn connect(&self) -> Result<(), CmError> {
        let mut guard = self.client.lock().await;
        if guard.is_none() {
            *guard = Some(Self::login().await?);
            self.connected.send_replace(true);
        }
        Ok(())
    }

    async fn disconnect(&self) {
        let mut guard = self.client.lock().await;
        if guard.take().is_some() {
            info!("Steam connection closed");
        }
        self.connected.send_replace(false);
    }

    async fn published_file_details(&self, app_id: u32, ids: &[u64]) -> Result<Vec<PublishedFileDetails>, CmError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = details_request(app_id, ids).encode_to_vec();
        let response: steamroom::generated::CPublishedFileGetDetailsResponse =
            self.service("PublishedFile.GetDetails#1", body).await?;
        Ok(response.publishedfiledetails)
    }

    async fn change_history(&self, published_file_id: u64, count: u32) -> Result<Vec<ChangeLog>, CmError> {
        let body = change_history_request(published_file_id, count).encode_to_vec();
        let response: steamroom::generated::CPublishedFileGetChangeHistoryResponse =
            self.service("PublishedFile.GetChangeHistory#1", body).await?;
        Ok(response.changes)
    }

    async fn query_files(
        &self,
        request: CPublishedFileQueryFilesRequest,
    ) -> Result<CPublishedFileQueryFilesResponse, CmError> {
        self.service("PublishedFile.QueryFiles#1", request.encode_to_vec()).await
    }

    async fn app_info(&self, app_id: u32) -> Result<Option<AppInfo>, CmError> {
        let data = self
            .call("PICS app info", move |client| async move {
                let tokens = client.pics_get_access_tokens(&[AppId(app_id)]).await?;
                let token = tokens
                    .into_iter()
                    .find(|t| t.app_id == AppId(app_id))
                    .unwrap_or(AccessToken { app_id: AppId(app_id), token: 0 });
                let infos = client.pics_get_product_info(&[token]).await?;
                Ok(infos.into_iter().find(|i| i.app_id.is_none_or(|a| a == AppId(app_id))).and_then(|i| i.kv_data))
            })
            .await?;
        match data {
            None => Ok(None),
            Some(data) => AppInfo::parse(app_id, &data)
                .map(Some)
                .map_err(|reason| CmError::Refused { request: format!("app info of {app_id}"), reason }),
        }
    }

    async fn depot_key(&self, depot_id: u32, app_id: u32) -> Result<DepotKey, CmError> {
        self.call("depot key", move |client| async move {
            client.get_depot_decryption_key(DepotId(depot_id), AppId(app_id)).await
        })
        .await
    }
}
