//! REST request of the sequence action `RestRequest`.
//!
//! Port of `TrebuchetLib/Sequences/SequenceActionSendRESTQuery.cs`. The URL, body and header values come already
//! macro-expanded; what to do with an error (`CancelOnFailure`) is the sequence runner's decision.

use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, USER_AGENT};

use crate::text::starts_with_ascii_ignore_case;

/// Default headers of a new action (C# `Headers`).
pub const DEFAULT_REST_HEADERS: &str = "Content-Type:application/json";

/// Default timeout of a new action (C# `TimeOut`, 10 s).
pub const DEFAULT_REST_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest timeout; zero (or a negative/infinite C# value) also becomes this (C# `MaxTimeOut`, 5 min).
pub const MAX_REST_TIMEOUT: Duration = Duration::from_secs(300);

/// Content type of the body unless a header sets one (.NET `StringContent`).
pub const DEFAULT_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// HTTP method of the action; the numbers are stored in the save (C# `HttpMethod` index).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RestMethod {
    /// 0 (and any unknown number).
    #[default]
    Get,
    /// 1.
    Post,
    /// 2.
    Put,
    /// 3.
    Patch,
    /// 4.
    Trace,
    /// 5.
    Delete,
}

impl RestMethod {
    /// The method for a stored number; unknown numbers are GET (C# `GetMethod`).
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Post,
            2 => Self::Put,
            3 => Self::Patch,
            4 => Self::Trace,
            5 => Self::Delete,
            _ => Self::Get,
        }
    }

    /// The stored number.
    pub fn index(self) -> i32 {
        match self {
            Self::Get => 0,
            Self::Post => 1,
            Self::Put => 2,
            Self::Patch => 3,
            Self::Trace => 4,
            Self::Delete => 5,
        }
    }

    /// The method name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Trace => "TRACE",
            Self::Delete => "DELETE",
        }
    }

    fn to_reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Put => reqwest::Method::PUT,
            Self::Patch => reqwest::Method::PATCH,
            Self::Trace => reqwest::Method::TRACE,
            Self::Delete => reqwest::Method::DELETE,
        }
    }
}

/// A REST request (the fields of the C# action, expanded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestRequest {
    /// Target URL.
    pub url: String,
    /// Method.
    pub method: RestMethod,
    /// Body, sent with every method.
    pub body: String,
    /// Headers, one `Name:Value` per line.
    pub headers: String,
    /// Timeout; see [`effective_rest_timeout`].
    pub timeout: Duration,
}

impl Default for RestRequest {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: RestMethod::Get,
            body: String::new(),
            headers: DEFAULT_REST_HEADERS.to_owned(),
            timeout: DEFAULT_REST_TIMEOUT,
        }
    }
}

/// Errors of a REST request; texts as .NET's where there is one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RestError {
    /// No URL.
    #[error("URL is invalid")]
    EmptyUrl,
    /// The URL cannot be used.
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),
    /// The answer was not 2xx (.NET `EnsureSuccessStatusCode`).
    #[error("Response status code does not indicate success: {status} ({reason}).")]
    Status {
        /// HTTP status code.
        status: u16,
        /// Status reason.
        reason: String,
    },
    /// No answer within the timeout.
    #[error("The request was canceled due to the configured HttpClient.Timeout of {0} seconds elapsing.")]
    Timeout(u64),
    /// Connection or protocol error.
    #[error("{0}")]
    Http(String),
}

/// `Name:Value` lines to headers (C# `ParseHeaders`): only the first colon separates (values contain colons too),
/// name and value trimmed, lines without name or value skipped. Lines end with `\n` or `\r\n`.
pub fn parse_rest_headers(text: &str) -> Vec<(String, String)> {
    text.split('\n')
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// The timeout used: zero or more than 5 minutes becomes 5 minutes, so a save cannot hold a sequence (and a restart
/// waiting for it) for ever.
pub fn effective_rest_timeout(timeout: Duration) -> Duration {
    if timeout.is_zero() || timeout > MAX_REST_TIMEOUT { MAX_REST_TIMEOUT } else { timeout }
}

/// The User-Agent of REST requests: `TotTrebuchet/<version>` (C# `ProcessUtil.GetAppVersion()`, four parts).
pub fn rest_user_agent(app_version: &str) -> String {
    format!("TotTrebuchet/{app_version}")
}

/// The headers sent for a request: User-Agent first (a header line cannot replace it), other headers once each (the
/// first line wins), `Content-*` headers on the body (the last line wins, `Content-Type` replaces the default; the
/// length always comes from the body). Names or values HTTP does not allow are skipped.
pub fn build_rest_headers(headers: &str, app_version: &str) -> HeaderMap {
    let mut map = HeaderMap::new();
    if let Ok(agent) = HeaderValue::from_str(&rest_user_agent(app_version)) {
        map.insert(USER_AGENT, agent);
    }
    let mut content = vec![(CONTENT_TYPE, HeaderValue::from_static(DEFAULT_CONTENT_TYPE))];
    for (key, value) in parse_rest_headers(headers) {
        let (Ok(name), Ok(value)) = (HeaderName::from_bytes(key.as_bytes()), HeaderValue::from_bytes(value.as_bytes()))
        else {
            continue;
        };
        if starts_with_ascii_ignore_case(&key, "Content-") {
            if name != CONTENT_LENGTH {
                content.retain(|(existing, _)| *existing != name);
                content.push((name, value));
            }
            continue;
        }
        if !map.contains_key(&name) {
            map.insert(name, value);
        }
    }
    for (name, value) in content {
        map.append(name, value);
    }
    map
}

/// Sends REST requests (C# `SequenceActionSendRESTQuery.Execute`).
#[derive(Debug, Clone)]
pub struct RestExecutor {
    http: reqwest::Client,
}

impl Default for RestExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl RestExecutor {
    /// An executor with its own HTTP client.
    pub fn new() -> Self {
        Self::with_http_client(reqwest::Client::new())
    }

    /// An executor using `http` (timeouts are set per request).
    pub fn with_http_client(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Sends the request; `Ok` with the status code of a 2xx answer. `app_version` goes into the User-Agent.
    pub async fn send(&self, request: &RestRequest, app_version: &str) -> Result<u16, RestError> {
        if request.url.is_empty() {
            return Err(RestError::EmptyUrl);
        }
        let url = reqwest::Url::parse(&request.url).map_err(|error| RestError::InvalidUrl(error.to_string()))?;
        let timeout = effective_rest_timeout(request.timeout);
        let response = self
            .http
            .request(request.method.to_reqwest(), url)
            .headers(build_rest_headers(&request.headers, app_version))
            .timeout(timeout)
            .body(request.body.clone())
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    RestError::Timeout(timeout.as_secs())
                } else {
                    RestError::Http(error.without_url().to_string())
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(RestError::Status {
                status: status.as_u16(),
                reason: status.canonical_reason().unwrap_or_default().to_owned(),
            });
        }
        Ok(status.as_u16())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{Reply, client, serve};

    #[test]
    fn methods_keep_their_numbers() {
        for index in 0..6 {
            assert_eq!(RestMethod::from_index(index).index(), index);
        }
        assert_eq!(RestMethod::from_index(9), RestMethod::Get);
        assert_eq!(RestMethod::from_index(3).as_str(), "PATCH");
    }

    #[test]
    fn headers_and_timeouts() {
        let parsed = parse_rest_headers("Authorization: Bearer a:b\r\n:x\nEmpty:\nno colon\n X-Key : v ");
        assert_eq!(parsed, [("Authorization".into(), "Bearer a:b".into()), ("X-Key".into(), "v".into())]);
        assert_eq!(effective_rest_timeout(Duration::ZERO), MAX_REST_TIMEOUT);
        assert_eq!(effective_rest_timeout(Duration::from_secs(301)), MAX_REST_TIMEOUT);
        assert_eq!(effective_rest_timeout(Duration::from_secs(10)), Duration::from_secs(10));

        let map = build_rest_headers(
            "Content-Type:text/csv\nUser-Agent:other\nX-A:1\nx-a:2\ncontent-type:application/json\nContent-Length:99\nBad Name:x",
            "0.9.39.0",
        );
        assert_eq!(map.get(USER_AGENT).unwrap(), "TotTrebuchet/0.9.39.0", "The User-Agent cannot be replaced");
        assert_eq!(map.get_all("x-a").iter().collect::<Vec<_>>(), ["1"], "The first line of a header wins");
        assert_eq!(
            map.get_all(CONTENT_TYPE).iter().collect::<Vec<_>>(),
            ["application/json"],
            "The last content header wins"
        );
        assert!(map.get(CONTENT_LENGTH).is_none() && map.len() == 3);
        assert_eq!(build_rest_headers("", "1.0.0.0").get(CONTENT_TYPE).unwrap(), DEFAULT_CONTENT_TYPE);
    }

    #[tokio::test]
    async fn sends_method_headers_and_body() {
        let (address, requests) = serve(|_, _| Reply::status(201, "")).await;
        let executor = RestExecutor::with_http_client(client());
        let request = RestRequest {
            url: format!("http://{address}/hook?server=1"),
            method: RestMethod::Post,
            body: r#"{"players":3,"name":"Grüße 😀"}"#.to_owned(),
            headers: "Content-Type:application/json\r\nAuthorization:Bearer abc:def".to_owned(),
            timeout: Duration::from_secs(10),
        };
        assert_eq!(executor.send(&request, "0.9.39.0").await, Ok(201));
        let get = RestRequest { url: format!("http://{address}/status"), ..RestRequest::default() };
        assert_eq!(executor.send(&get, "0.9.39.0").await, Ok(201));
        let delete = RestRequest { method: RestMethod::Delete, ..get.clone() };
        executor.send(&delete, "0.9.39.0").await.unwrap();

        let requests = requests.lock().unwrap();
        let post = &requests[0];
        assert_eq!((post.method.as_str(), post.target.as_str()), ("POST", "/hook?server=1"));
        assert_eq!(post.header("content-type"), Some("application/json"));
        assert_eq!(post.header_count("content-type"), 1);
        assert_eq!(post.header("authorization"), Some("Bearer abc:def"));
        assert_eq!(post.header("user-agent"), Some("TotTrebuchet/0.9.39.0"));
        assert_eq!(post.json()["name"], "Grüße 😀");
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[2].method, "DELETE");
    }

    #[tokio::test]
    async fn errors() {
        let (address, _) = serve(|request, _| {
            if request.target == "/slow" {
                Reply::status(200, "").delayed(Duration::from_secs(5))
            } else {
                Reply::status(404, "missing")
            }
        })
        .await;
        let executor = RestExecutor::with_http_client(client());
        assert_eq!(executor.send(&RestRequest::default(), "1").await, Err(RestError::EmptyUrl));
        let request = RestRequest { url: "not a url".to_owned(), ..RestRequest::default() };
        assert!(matches!(executor.send(&request, "1").await, Err(RestError::InvalidUrl(_))));

        let missing = RestRequest { url: format!("http://{address}/missing"), ..RestRequest::default() };
        let error = executor.send(&missing, "1").await.unwrap_err();
        assert_eq!(error, RestError::Status { status: 404, reason: "Not Found".to_owned() });
        assert_eq!(error.to_string(), "Response status code does not indicate success: 404 (Not Found).");

        let slow = RestRequest {
            url: format!("http://{address}/slow"),
            timeout: Duration::from_millis(300),
            ..RestRequest::default()
        };
        assert!(matches!(executor.send(&slow, "1").await, Err(RestError::Timeout(0))));

        // A closed port: a connection error, not a panic.
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = socket.local_addr().unwrap();
        drop(socket);
        let refused = RestRequest { url: format!("http://{closed}/"), ..RestRequest::default() };
        let error = executor.send(&refused, "1").await.unwrap_err();
        assert!(matches!(error, RestError::Http(_)) && !error.to_string().contains(&closed.to_string()));
    }
}
