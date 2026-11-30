//! HTTP access of the updater behind a small trait, so the logic is tested with fakes.

use std::future::Future;
use std::io;
use std::time::Duration;

/// Failure of an update check or download.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// The request failed (connection, TLS, ...).
    #[error("request failed: {0}")]
    Http(String),
    /// The server answered with an error status.
    #[error("server answered {0}")]
    Status(u16),
    /// No answer in time.
    #[error("request timed out")]
    Timeout,
    /// The release list is no valid JSON of releases.
    #[error("invalid release list: {0}")]
    Json(#[from] serde_json::Error),
    /// The download URL has no file name.
    #[error("invalid download URL: {0}")]
    InvalidUrl(String),
    /// The download has another size than the release lists (cut off, or not the file of the release).
    #[error("the download has {received} bytes, the release lists {expected}")]
    SizeMismatch {
        /// Size of the asset in the release list.
        expected: u64,
        /// Bytes received.
        received: u64,
    },
    /// Writing the file failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<reqwest::Error> for UpdateError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if let Some(status) = error.status() {
            Self::Status(status.as_u16())
        } else {
            Self::Http(error.to_string())
        }
    }
}

/// The two requests of the updater.
pub trait UpdateTransport: Send + Sync {
    /// GET `url` with the `User-Agent` and a timeout for the whole request; an error status is an error
    /// (`HttpClient.GetStringAsync`).
    fn get_text(
        &self,
        url: &str,
        user_agent: &str,
        timeout: Duration,
    ) -> impl Future<Output = Result<String, UpdateError>> + Send;

    /// GET `url` and hand the body to `sink` piece by piece (`GetStreamAsync` + copy).
    fn download(
        &self,
        url: &str,
        timeout: Duration,
        sink: &mut (dyn FnMut(&[u8]) -> io::Result<()> + Send),
    ) -> impl Future<Output = Result<(), UpdateError>> + Send;
}

/// The real transport: reqwest with rustls (needs a Tokio runtime with timers).
#[derive(Debug, Clone, Default)]
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// A transport with its own client.
    pub fn new() -> Self {
        Self::default()
    }
}

impl UpdateTransport for ReqwestTransport {
    async fn get_text(&self, url: &str, user_agent: &str, timeout: Duration) -> Result<String, UpdateError> {
        let response = self
            .client
            .get(url)
            .header(reqwest::header::USER_AGENT, user_agent)
            .timeout(timeout)
            .send()
            .await?
            .error_for_status()?;
        Ok(response.text().await?)
    }

    async fn download(
        &self,
        url: &str,
        timeout: Duration,
        sink: &mut (dyn FnMut(&[u8]) -> io::Result<()> + Send),
    ) -> Result<(), UpdateError> {
        // HttpClient.Timeout (15 s) covered the request until the answer; each part of the data has the same time
        // here, so a download that stalls ends instead of waiting for ever.
        let response =
            tokio::time::timeout(timeout, self.client.get(url).send()).await.map_err(|_| UpdateError::Timeout)??;
        let mut response = response.error_for_status()?;
        while let Some(chunk) =
            tokio::time::timeout(timeout, response.chunk()).await.map_err(|_| UpdateError::Timeout)??
        {
            sink(&chunk)?;
        }
        Ok(())
    }
}
