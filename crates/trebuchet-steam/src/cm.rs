//! Requests to the Steam network (CM servers) besides the downloads themselves: workshop details with tags,
//! change notes, the workshop search, PICS app info and depot keys.
//!
//! In the C# version these go through the SteamKit session of the DepotDownloader fork (`Steam3Session`). Here
//! they are a trait, implemented by [`crate::session::SteamroomSession`] and by fakes in the tests.

use crate::app_info::AppInfo;
use async_trait::async_trait;
use steamroom::depot::DepotKey;
use steamroom::generated::{CPublishedFileQueryFilesRequest, CPublishedFileQueryFilesResponse, PublishedFileDetails};

/// One entry of the change history of a workshop item (`CPublishedFile_GetChangeHistory_Response.ChangeLog`).
pub type ChangeLog = steamroom::generated::c_published_file_get_change_history_response::ChangeLog;

/// Why a request to Steam gave nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CmError {
    /// No connection to Steam: the login failed or Steam is not reachable.
    #[error("not connected to Steam: {0}")]
    NotConnected(String),
    /// Steam answered with an error (an `EResult` other than OK, access denied).
    #[error("Steam refused {request}: {reason}")]
    Refused { request: String, reason: String },
    /// The connection broke during the request or Steam did not answer in time.
    #[error("{request} failed: {reason}")]
    Failed { request: String, reason: String },
}

/// The requests Trebuchet makes on its Steam connection (anonymous login, like the C# version).
#[async_trait]
pub trait SteamCm: Send + Sync {
    /// Logged on now (`Steam.IsConnected`).
    fn is_connected(&self) -> bool;

    /// Connects and logs on anonymously when needed (`Steam.WaitSteamConnectionAsync`, `Steam.Connect`).
    async fn connect(&self) -> Result<(), CmError>;

    /// Drops the connection without logging off; the next request connects again
    /// (`Steam3Session.Disconnect(sendLogOff: false)`).
    async fn disconnect(&self);

    /// `PublishedFile.GetDetails#1` with `appid`, `includetags` and `short_description`
    /// (`Steam3Session.GetPublishedFileDetails(appId, ids)`). No request for an empty list.
    async fn published_file_details(&self, app_id: u32, ids: &[u64]) -> Result<Vec<PublishedFileDetails>, CmError>;

    /// `PublishedFile.GetChangeHistory#1` from the newest entry on (`Steam3Session.GetChangeHistory`).
    async fn change_history(&self, published_file_id: u64, count: u32) -> Result<Vec<ChangeLog>, CmError>;

    /// `PublishedFile.QueryFiles#1` (`Steam3Session.QueryPublishedFileSearch`).
    async fn query_files(
        &self,
        request: CPublishedFileQueryFilesRequest,
    ) -> Result<CPublishedFileQueryFilesResponse, CmError>;

    /// Fresh PICS app info (`Steam3Session.RequestAppInfo(appId, bForce: true)`); `None` for an unknown app.
    async fn app_info(&self, app_id: u32) -> Result<Option<AppInfo>, CmError>;

    /// Decryption key of a depot (`Steam3Session.RequestDepotKey`).
    async fn depot_key(&self, depot_id: u32, app_id: u32) -> Result<DepotKey, CmError>;
}

/// `CPublishedFile_GetDetails_Request` of `Steam3Session.GetPublishedFileDetails`.
pub fn details_request(app_id: u32, ids: &[u64]) -> steamroom::generated::CPublishedFileGetDetailsRequest {
    steamroom::generated::CPublishedFileGetDetailsRequest {
        publishedfileids: ids.to_vec(),
        appid: Some(app_id),
        includetags: Some(true),
        short_description: Some(true),
        ..Default::default()
    }
}

/// `CPublishedFile_GetChangeHistory_Request` of `Steam3Session.GetChangeHistory`.
pub fn change_history_request(
    published_file_id: u64,
    count: u32,
) -> steamroom::generated::CPublishedFileGetChangeHistoryRequest {
    steamroom::generated::CPublishedFileGetChangeHistoryRequest {
        publishedfileid: Some(published_file_id),
        total_only: Some(false),
        startindex: Some(0),
        count: Some(count),
        language: Some(0),
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A scripted [`SteamCm`] for the tests.

    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    pub(crate) struct FakeCm {
        pub connectable: AtomicBool,
        pub connected: AtomicBool,
        pub connects: AtomicUsize,
        pub disconnects: AtomicUsize,
        /// Details per app.
        pub details: Mutex<HashMap<u32, Vec<PublishedFileDetails>>>,
        pub details_calls: Mutex<Vec<(u32, Vec<u64>)>>,
        pub details_error: Mutex<Option<CmError>>,
        pub changes: Mutex<Result<Vec<ChangeLog>, CmError>>,
        pub change_calls: Mutex<Vec<(u64, u32)>>,
        pub query: Mutex<Option<Result<CPublishedFileQueryFilesResponse, CmError>>>,
        pub query_calls: Mutex<Vec<CPublishedFileQueryFilesRequest>>,
        pub apps: Mutex<HashMap<u32, Result<AppInfo, CmError>>>,
        pub app_calls: Mutex<Vec<u32>>,
        /// Depots whose key is refused.
        pub denied_depots: Mutex<Vec<u32>>,
    }

    impl FakeCm {
        pub(crate) fn online() -> Self {
            Self {
                connectable: AtomicBool::new(true),
                connected: AtomicBool::new(false),
                connects: AtomicUsize::new(0),
                disconnects: AtomicUsize::new(0),
                details: Mutex::default(),
                details_calls: Mutex::default(),
                details_error: Mutex::default(),
                changes: Mutex::new(Ok(Vec::new())),
                change_calls: Mutex::default(),
                query: Mutex::default(),
                query_calls: Mutex::default(),
                apps: Mutex::default(),
                app_calls: Mutex::default(),
                denied_depots: Mutex::default(),
            }
        }

        pub(crate) fn offline() -> Self {
            let fake = Self::online();
            fake.connectable.store(false, Ordering::SeqCst);
            fake
        }

        fn check(&self, request: &str) -> Result<(), CmError> {
            if self.connected.load(Ordering::SeqCst) || self.connectable.load(Ordering::SeqCst) {
                self.connected.store(true, Ordering::SeqCst);
                Ok(())
            } else {
                Err(CmError::NotConnected(format!("{request}: offline")))
            }
        }
    }

    #[async_trait]
    impl SteamCm for FakeCm {
        fn is_connected(&self) -> bool {
            self.connected.load(Ordering::SeqCst)
        }

        async fn connect(&self) -> Result<(), CmError> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            self.check("connect")
        }

        async fn disconnect(&self) {
            self.disconnects.fetch_add(1, Ordering::SeqCst);
            self.connected.store(false, Ordering::SeqCst);
        }

        async fn published_file_details(&self, app_id: u32, ids: &[u64]) -> Result<Vec<PublishedFileDetails>, CmError> {
            self.check("details")?;
            self.details_calls.lock().unwrap().push((app_id, ids.to_vec()));
            if let Some(e) = self.details_error.lock().unwrap().clone() {
                return Err(e);
            }
            let all = self.details.lock().unwrap().get(&app_id).cloned().unwrap_or_default();
            Ok(all.into_iter().filter(|d| ids.contains(&d.publishedfileid.unwrap_or(0))).collect())
        }

        async fn change_history(&self, published_file_id: u64, count: u32) -> Result<Vec<ChangeLog>, CmError> {
            self.check("changes")?;
            self.change_calls.lock().unwrap().push((published_file_id, count));
            self.changes.lock().unwrap().clone()
        }

        async fn query_files(
            &self,
            request: CPublishedFileQueryFilesRequest,
        ) -> Result<CPublishedFileQueryFilesResponse, CmError> {
            self.check("query")?;
            self.query_calls.lock().unwrap().push(request);
            self.query.lock().unwrap().clone().unwrap_or_else(|| Ok(Default::default()))
        }

        async fn app_info(&self, app_id: u32) -> Result<Option<AppInfo>, CmError> {
            self.check("app info")?;
            self.app_calls.lock().unwrap().push(app_id);
            match self.apps.lock().unwrap().get(&app_id) {
                None => Ok(None),
                Some(Ok(info)) => Ok(Some(info.clone())),
                Some(Err(e)) => Err(e.clone()),
            }
        }

        async fn depot_key(&self, depot_id: u32, _app_id: u32) -> Result<DepotKey, CmError> {
            self.check("depot key")?;
            if self.denied_depots.lock().unwrap().contains(&depot_id) {
                return Err(CmError::Refused { request: "depot key".into(), reason: "AccessDenied".into() });
            }
            Ok(DepotKey([depot_id as u8; 32]))
        }
    }

    /// Details as `PublishedFile.GetDetails` returns them.
    pub(crate) fn details(id: u64, tags: &[&str]) -> PublishedFileDetails {
        PublishedFileDetails {
            publishedfileid: Some(id),
            tags: tags
                .iter()
                .map(|t| steamroom::generated::published_file_details::Tag {
                    tag: Some(t.to_string()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
}
