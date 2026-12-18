//! `ModApiChecks` (the publisher part), against fakes and with paused time.

use super::*;
use crate::key_store::tests::{FakeProtector, KEY};
use crate::payload::tests::{info, status, versions};
use std::sync::atomic::AtomicI32;
use trebuchet_discord::actions::{BotActionResult, WorkshopChange};
use trebuchet_discord::status_message::BotServerStatus;

struct FakeActions {
    instance_count: AtomicI32,
    statuses: Mutex<Vec<BotServerStatus>>,
    changes: broadcast::Sender<()>,
    versions: broadcast::Sender<Arc<Vec<BotModVersion>>>,
}

impl FakeActions {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            instance_count: AtomicI32::new(2),
            statuses: Mutex::new(vec![status()]),
            changes: broadcast::channel(16).0,
            versions: broadcast::channel(4).0,
        })
    }
}

#[async_trait]
impl BotActions for FakeActions {
    fn instance_count(&self) -> i32 {
        self.instance_count.load(Ordering::SeqCst)
    }

    async fn statuses(&self, _: &CancellationToken) -> Vec<BotServerStatus> {
        lock(&self.statuses).clone()
    }

    fn subscribe_status_changes(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    async fn postpone(&self, _: i32, _: i32, _: &str, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn resume(&self, _: i32, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn cancel(&self, _: i32, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn restart(&self, _: i32, _: Duration, _: &str, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn stop(&self, _: i32, _: Duration, _: &str, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn start(&self, _: i32, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn update(&self, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }

    async fn check_updates(&self, _: &CancellationToken) -> BotActionResult {
        BotActionResult::failed("unused")
    }
}

#[async_trait]
impl BotModUpdates for FakeActions {
    fn subscribe_mod_versions(&self) -> broadcast::Receiver<Arc<Vec<BotModVersion>>> {
        self.versions.subscribe()
    }

    async fn change_of(&self, _: u64, _: &CancellationToken) -> Option<WorkshopChange> {
        None
    }
}

struct FakeSource(Mutex<Option<ModApiServerInfo>>);

#[async_trait]
impl ModApiSource for FakeSource {
    async fn server_info(&self, _: i32) -> Option<ModApiServerInfo> {
        lock(&self.0).clone()
    }
}

#[derive(Default)]
struct FakeServer {
    requests: Mutex<Vec<(String, String, String)>>,
    answer: Mutex<Option<Result<(u16, String), TransportError>>>,
}

impl FakeServer {
    fn count(&self) -> usize {
        lock(&self.requests).len()
    }

    fn last_body(&self) -> String {
        lock(&self.requests).last().map(|r| r.2.clone()).unwrap_or_default()
    }

    fn answer(&self, answer: Result<(u16, String), TransportError>) {
        *lock(&self.answer) = Some(answer);
    }
}

#[async_trait]
impl ModApiTransport for FakeServer {
    async fn post(&self, url: &Url, key: &str, json: String) -> Result<(u16, String), TransportError> {
        lock(&self.requests).push((url.to_string(), key.to_string(), json));
        lock(&self.answer).clone().unwrap_or(Ok((200, r#"{"ok":true}"#.into())))
    }
}

struct Setup {
    publisher: Arc<ModApiPublisher>,
    actions: Arc<FakeActions>,
    source: Arc<FakeSource>,
    server: Arc<FakeServer>,
    _dir: tempfile::TempDir,
}

fn setup(config: ModApiConfig, with_key: bool) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let keys = ModApiKeyStore::with_protector(dir.path().join("modapi.enhanced.key"), Arc::new(FakeProtector));
    if with_key {
        keys.save(KEY).unwrap();
    }
    let actions = FakeActions::new();
    let source = Arc::new(FakeSource(Mutex::new(Some(info()))));
    let server = Arc::new(FakeServer::default());
    let publisher = ModApiPublisher::new(PublisherParts {
        config,
        keys,
        actions: actions.clone(),
        mod_updates: Some(actions.clone()),
        source: source.clone(),
        transport: server.clone(),
        external_ip: Some(Arc::new(|| Box::pin(async { "1.2.3.4".to_string() }))),
        timing: ModApiTiming::default(),
    });
    Setup { publisher, actions, source, server, _dir: dir }
}

fn configured(enabled: bool) -> ModApiConfig {
    ModApiConfig {
        enabled,
        push_url: "https://example.org/modapi/push.php?secret=query".into(),
        server_id: "sul".into(),
        ..ModApiConfig::default()
    }
}

// A 429 became a plain server error: its Retry-After was lost and "Send now" asked again at once.
#[tokio::test(start_paused = true)]
async fn a_rate_limit_is_waited_for_also_by_hand() {
    use ModApiPushOutcome as O;
    assert_eq!(retry_after(" 120 "), Some(Duration::from_secs(120)));
    assert_eq!(retry_after("999999"), Some(MAX_RETRY_AFTER), "a wrong value does not stop the sending for long");
    assert_eq!(retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    assert_eq!(retry_after("0"), None);

    let s = setup(configured(false), true);
    s.server.answer(Ok((429, "120".into())));
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::ServerError && result.status_code == 429 && s.server.count() == 1);
    s.server.answer(Ok((200, String::new())));
    let result = s.publisher.send_now().await;
    assert!(result.status_code == 429 && s.server.count() == 1, "not asked again while it asked to wait");
    assert!(result.detail.contains("120 s"), "{}", result.detail);
    tokio::time::advance(Duration::from_secs(121)).await;
    assert!(s.publisher.send_now().await.success() && s.server.count() == 2, "after the wait it is sent");
}

#[tokio::test(start_paused = true)]
async fn sending_by_hand_and_the_answers_of_the_api() {
    use ModApiPushOutcome as O;
    let s = setup(configured(false), false);
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::NoKey && s.server.count() == 0, "without a key nothing is sent");

    let s = setup(configured(false), true);
    let result = s.publisher.send_now().await;
    assert!(result.success() && s.server.count() == 1, "sending by hand works while automatic sending is off");
    let (url, key, body) = lock(&s.server.requests)[0].clone();
    assert_eq!(key, KEY, "the key goes in X-ModAPI-Key");
    assert!(url.starts_with("https://example.org/modapi/push.php"));
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sent["Modlist"].as_array().unwrap().len(), 3);
    assert_eq!(sent["Server"], "sul");
    assert_eq!(sent["Connection"]["IpAddress"], "1.2.3.4", "without a public address the external IP is sent");
    assert!(s.publisher.last_result().is_some_and(|(r, _)| r.success()));

    s.publisher.settings_changed(ModApiConfig { public_address: "play.example.org".into(), ..configured(false) });
    s.publisher.send_now().await;
    assert!(s.server.last_body().contains("\"play.example.org\""), "a public address goes instead");

    s.server.answer(Ok((401, String::new())));
    assert_eq!(s.publisher.send_now().await.outcome, O::Unauthorized, "401 is a wrong key");
    s.server.answer(Ok((400, r#"{"error":"invalid modlist entry"}"#.into())));
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::Rejected && result.detail == "invalid modlist entry", "400 with the reason");
    s.server.answer(Ok((413, String::new())));
    assert_eq!(s.publisher.send_now().await.outcome, O::TooLarge);
    let before = s.server.count();
    s.server.answer(Ok((302, String::new())));
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::Redirected && s.server.count() == before + 1, "a redirect is not followed");
    s.server.answer(Ok((500, String::new())));
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::ServerError && result.status_code == 500);
    s.server.answer(Err(TransportError::Timeout));
    let result = s.publisher.send_now().await;
    assert!(result.outcome == O::Unreachable && result.detail == "timeout");
    s.server.answer(Ok((200, String::new())));

    let before = s.server.count();
    s.publisher.settings_changed(ModApiConfig { push_url: "http://example.org/push.php".into(), ..configured(false) });
    assert_eq!(s.publisher.send_now().await.outcome, O::InvalidUrl);
    assert_eq!(s.server.count(), before, "plain http is never used");
    s.publisher.settings_changed(ModApiConfig { push_url: String::new(), ..configured(false) });
    assert_eq!(s.publisher.send_now().await.outcome, O::NotConfigured);
    s.publisher.settings_changed(ModApiConfig { instance: 5, ..configured(false) });
    assert_eq!(s.publisher.send_now().await.outcome, O::InvalidInstance, "an instance that does not exist");
    s.publisher.settings_changed(ModApiConfig { server_id: "SUL".into(), ..configured(false) });
    assert_eq!(s.publisher.send_now().await.outcome, O::InvalidServerId);
    s.publisher.settings_changed(configured(false));
    *lock(&s.source.0) = None;
    assert_eq!(s.publisher.send_now().await.outcome, O::LauncherUnavailable);
    assert_eq!(s.server.count(), before, "nothing went out for settings that do not work");
}

#[tokio::test(start_paused = true)]
async fn the_loop_sends_on_changes_and_keeps_the_api_fresh() {
    let s = setup(configured(false), true);
    s.publisher.start(&tokio::runtime::Handle::current());
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(s.server.count(), 0, "switched off nothing goes out automatically");
    assert!(s.publisher.last_result().is_some_and(|(r, _)| r.outcome == ModApiPushOutcome::Disabled));

    s.publisher.settings_changed(configured(true));
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.server.count(), 1, "switched on it sends soon");

    for _ in 0..5 {
        s.actions.changes.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.server.count(), 2, "several changes in a row are one push");

    let mut checked = versions();
    checked[1].title = "First v2".into();
    s.actions.versions.send(Arc::new(checked)).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.server.count(), 3);
    assert!(s.server.last_body().contains("First v2"), "checked mod versions are sent");

    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(s.server.count(), 4, "a heartbeat keeps the API fresh");

    s.publisher.shutdown();
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert_eq!(s.server.count(), 4, "nothing goes out after closing");
}

#[tokio::test(start_paused = true)]
async fn failures_wait_longer_and_longer() {
    assert_eq!(backoff(1), Duration::from_secs(60));
    assert_eq!(backoff(3), Duration::from_secs(240));
    assert_eq!(backoff(5), Duration::from_secs(600));
    assert_eq!(backoff(50), Duration::from_secs(600));

    let s = setup(configured(true), true);
    s.server.answer(Ok((500, String::new())));
    s.publisher.start(&tokio::runtime::Handle::current());
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(s.server.count(), 1);
    // A change while the API fails does not shorten the wait of a minute.
    s.actions.changes.send(()).unwrap();
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(s.server.count(), 1, "a change does not shorten the wait");
    tokio::time::sleep(Duration::from_secs(35)).await;
    assert_eq!(s.server.count(), 2, "retried after a minute");
    tokio::time::sleep(Duration::from_secs(70)).await;
    assert_eq!(s.server.count(), 2, "then after two minutes");
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(s.server.count(), 3);
    // New settings: the wait is over.
    s.server.answer(Ok((200, String::new())));
    s.publisher.settings_changed(configured(true));
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.server.count(), 4, "new settings are tried at once");
    s.publisher.shutdown();
}

/// Answers one request on 127.0.0.1 with `head` and then `body` (`endless`: again and again until the client goes).
async fn answer_once(head: &'static str, body: Vec<u8>, endless: bool) -> Url {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // The whole request (head and body) is read, so closing never resets the connection.
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = stream.read(&mut chunk).await.unwrap_or(0);
            request.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&request).to_lowercase();
            let complete = text.split_once("\r\n\r\n").is_some_and(|(head, rest)| {
                let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).map(str::trim);
                rest.len() >= length.and_then(|l| l.parse().ok()).unwrap_or(0)
            });
            if read == 0 || complete {
                break;
            }
        }
        stream.write_all(head.as_bytes()).await.unwrap();
        while stream.write_all(&body).await.is_ok() && endless {}
        let _ = stream.shutdown().await;
    });
    Url::parse(&format!("http://{address}/push")).unwrap()
}

#[tokio::test]
async fn refusals_are_read_only_up_to_a_limit() {
    let transport = HttpTransport { client: reqwest::Client::builder().no_proxy().build().unwrap() };
    let reason = br#"{"error":"invalid modlist entry"}"#.to_vec();
    let short = answer_once("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n", reason, false).await;
    let (code, body) = transport.post(&short, KEY, "{}".into()).await.unwrap();
    assert_eq!((code, error_of(&body).as_str()), (400, "invalid modlist entry"));
    // No Content-Length and a body that never ends: abandoned at 1 KiB instead of read into memory.
    let endless = answer_once("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n", vec![b'x'; 64 * 1024], true);
    let posted = tokio::time::timeout(Duration::from_secs(10), transport.post(&endless.await, KEY, "{}".into())).await;
    assert_eq!(posted.expect("not read to the end"), Ok((400, String::new())));
}
