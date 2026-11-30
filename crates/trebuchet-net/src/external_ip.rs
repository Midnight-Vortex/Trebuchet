//! Public IP of this machine (connection info, the `{ip}` macro, IP change notices).
//!
//! Port of `TrebuchetLib/Services/ExternalIpProvider.cs`: the endpoints are asked in order, each with a 6 s timeout;
//! the first answer that is an IP address is cached for 10 minutes. When every endpoint fails the last known address
//! is kept (and returned).

use std::net::IpAddr;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The endpoints asked in order (C# `Endpoints`).
pub const EXTERNAL_IP_ENDPOINTS: [&str; 3] =
    ["https://api.ipify.org", "https://checkip.amazonaws.com", "https://icanhazip.com"];

/// Timeout of each endpoint (C# `HttpClient.Timeout`, 6 s).
pub const EXTERNAL_IP_TIMEOUT: Duration = Duration::from_secs(6);

/// How long a found address is used without asking again (10 minutes).
pub const EXTERNAL_IP_CACHE_DURATION: Duration = Duration::from_secs(600);

#[derive(Debug, Default)]
struct Cache {
    address: String,
    fetched: Option<Instant>,
}

/// Looks up and caches the public IP (C# static class `ExternalIpProvider`; [`ExternalIpProvider::shared`] is the
/// process-wide instance).
#[derive(Debug)]
pub struct ExternalIpProvider {
    endpoints: Vec<String>,
    http: reqwest::Client,
    gate: tokio::sync::Mutex<()>,
    cache: Mutex<Cache>,
}

impl Default for ExternalIpProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ExternalIpProvider {
    /// A provider asking [`EXTERNAL_IP_ENDPOINTS`].
    pub fn new() -> Self {
        Self::with_endpoints(EXTERNAL_IP_ENDPOINTS)
    }

    /// A provider asking other endpoints (tests, mirrors), in order.
    pub fn with_endpoints<I, S>(endpoints: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            endpoints: endpoints.into_iter().map(Into::into).collect(),
            http: reqwest::Client::new(),
            gate: tokio::sync::Mutex::new(()),
            cache: Mutex::new(Cache::default()),
        }
    }

    /// Uses `http` for the requests (the 6 s timeout is set per request).
    pub fn with_http_client(mut self, http: reqwest::Client) -> Self {
        self.http = http;
        self
    }

    /// The process-wide provider, like the C# static class.
    pub fn shared() -> &'static ExternalIpProvider {
        static SHARED: OnceLock<ExternalIpProvider> = OnceLock::new();
        SHARED.get_or_init(ExternalIpProvider::new)
    }

    /// The last known address, empty when never found (C# `Cached`).
    pub fn cached(&self) -> String {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner).address.clone()
    }

    /// The public IP (C# `GetAsync`): the cached one when found less than 10 minutes ago (unless `force`), else asked
    /// again. Returns the last known address (possibly empty) when no endpoint answers.
    pub async fn get(&self, force: bool) -> String {
        if !force && let Some(address) = self.fresh() {
            return address;
        }
        let _gate = self.gate.lock().await;
        if !force && let Some(address) = self.fresh() {
            return address;
        }
        for endpoint in &self.endpoints {
            if let Some(address) = self.ask(endpoint).await {
                let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
                cache.address = address.clone();
                cache.fetched = Some(Instant::now());
                return address;
            }
        }
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.fetched = Some(Instant::now());
        cache.address.clone()
    }

    fn fresh(&self) -> Option<String> {
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let recent = cache.fetched.is_some_and(|at| at.elapsed() < EXTERNAL_IP_CACHE_DURATION);
        (recent && !cache.address.is_empty()).then(|| cache.address.clone())
    }

    /// One endpoint: a 2xx answer whose trimmed text is an IP address.
    async fn ask(&self, endpoint: &str) -> Option<String> {
        let response = self.http.get(endpoint).timeout(EXTERNAL_IP_TIMEOUT).send().await.ok()?;
        let text = response.error_for_status().ok()?.text().await.ok()?;
        let text = text.trim();
        text.parse::<IpAddr>().is_ok().then(|| text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{Reply, client, serve};

    #[test]
    fn default_endpoints() {
        assert_eq!(EXTERNAL_IP_ENDPOINTS[0], "https://api.ipify.org");
        assert_eq!(ExternalIpProvider::new().endpoints.len(), 3);
        assert!(std::ptr::eq(ExternalIpProvider::shared(), ExternalIpProvider::shared()));
    }

    #[tokio::test]
    async fn asks_in_order_and_caches() {
        let (address, requests) = serve(|request, _| match request.target.as_str() {
            "/broken" => Reply::status(500, "1.2.3.4"),
            "/html" => Reply::status(200, "<html>no ip</html>"),
            _ => Reply::status(200, "  203.0.113.7\n"),
        })
        .await;
        let provider = ExternalIpProvider::with_endpoints([
            format!("http://{address}/broken"),
            format!("http://{address}/html"),
            format!("http://{address}/ip"),
        ])
        .with_http_client(client());
        assert_eq!(provider.cached(), "");
        assert_eq!(provider.get(false).await, "203.0.113.7");
        assert_eq!(provider.cached(), "203.0.113.7");
        assert_eq!(requests.lock().unwrap().len(), 3, "Failed and non-IP answers try the next endpoint");
        assert_eq!(provider.get(false).await, "203.0.113.7");
        assert_eq!(requests.lock().unwrap().len(), 3, "Cached for 10 minutes");
        assert_eq!(provider.get(true).await, "203.0.113.7");
        assert_eq!(requests.lock().unwrap().len(), 6, "Forced asks again");
    }

    #[tokio::test]
    async fn failures_keep_the_last_address() {
        let (address, _) =
            serve(
                |request, _| {
                    if request.target == "/v6" { Reply::status(200, "2001:db8::1") } else { Reply::status(503, "") }
                },
            )
            .await;
        let provider =
            ExternalIpProvider::with_endpoints([format!("http://{address}/down")]).with_http_client(client());
        assert_eq!(provider.get(true).await, "", "Never found: empty");

        let provider = ExternalIpProvider::with_endpoints([format!("http://{address}/v6")]).with_http_client(client());
        assert_eq!(provider.get(false).await, "2001:db8::1", "IPv6 answers count");
        let failing = ExternalIpProvider { endpoints: vec![format!("http://{address}/down")], ..provider };
        assert_eq!(failing.get(true).await, "2001:db8::1", "Failures keep the last known address");
    }
}
