//! End to end against a real PHP Mod API (`ModAPI/` of the branch `ModAPI`, e.g. `php -S 127.0.0.1:8099`), as the C#
//! `ModApiChecks.EndToEnd`. Runs only when `MODAPI_E2E_URL` (the folder, e.g. `http://127.0.0.1:8099/`),
//! `MODAPI_E2E_KEY` and `MODAPI_E2E_SERVER` are set; otherwise it passes without doing anything.

use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use trebuchet_discord::actions::{BotActionResult, BotActions};
use trebuchet_discord::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use trebuchet_modapi::key_store::KeyProtector;
use trebuchet_modapi::publisher::{ModApiTiming, PublisherParts};
use trebuchet_modapi::{
    HttpTransport, ModApiConfig, ModApiKeyStore, ModApiPublisher, ModApiPushOutcome, ModApiServerInfo, ModApiSource,
};

struct Plain;

impl KeyProtector for Plain {
    fn protect(&self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        Ok(data.to_vec())
    }

    fn unprotect(&self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        Ok(data.to_vec())
    }
}

struct Actions(broadcast::Sender<()>);

#[async_trait]
impl BotActions for Actions {
    fn instance_count(&self) -> i32 {
        1
    }

    async fn statuses(&self, _: &CancellationToken) -> Vec<BotServerStatus> {
        vec![BotServerStatus::new(
            0,
            "Schatten und Licht",
            BotServerState::Online,
            12,
            40,
            Some(chrono::Utc::now() - chrono::TimeDelta::hours(2)),
            BotPendingAction::None,
            None,
            None,
        )]
    }

    fn subscribe_status_changes(&self) -> broadcast::Receiver<()> {
        self.0.subscribe()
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

struct Source(Vec<String>);

#[async_trait]
impl ModApiSource for Source {
    async fn server_info(&self, _: i32) -> Option<ModApiServerInfo> {
        Some(ModApiServerInfo {
            mod_list: self.0.clone(),
            server_name: "Schatten und Licht".into(),
            port: 7777,
            password: "passwd".into(),
        })
    }
}

fn publisher(base: &str, server: &str, key: &str, dir: &std::path::Path, mods: &[&str]) -> Arc<ModApiPublisher> {
    let keys = ModApiKeyStore::with_protector(dir.join(format!("{}.key", key.len())), Arc::new(Plain));
    keys.save(key).unwrap();
    ModApiPublisher::new(PublisherParts {
        config: ModApiConfig {
            enabled: false,
            push_url: format!("{base}push.php"),
            server_id: server.into(),
            public_address: "54.38.92.192".into(),
            ..ModApiConfig::default()
        },
        keys,
        actions: Arc::new(Actions(broadcast::channel(1).0)),
        mod_updates: None,
        source: Arc::new(Source(mods.iter().map(|s| s.to_string()).collect())),
        transport: Arc::new(HttpTransport::new().unwrap()),
        external_ip: None,
        timing: ModApiTiming::default(),
    })
}

/// What the API shows for the server (`index.php?format=json`).
async fn shown(base: &str, server: &str) -> serde_json::Value {
    let text =
        reqwest::get(format!("{base}index.php?server={server}&format=json")).await.unwrap().text().await.unwrap();
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn pushes_are_accepted_by_the_php_api() {
    let (Ok(base), Ok(key), Ok(server)) =
        (std::env::var("MODAPI_E2E_URL"), std::env::var("MODAPI_E2E_KEY"), std::env::var("MODAPI_E2E_SERVER"))
    else {
        eprintln!("MODAPI_E2E_URL, MODAPI_E2E_KEY and MODAPI_E2E_SERVER are not set: skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mods = ["2886779102", r"D:\Steam\steamapps\workshop\content\440900\880454836\Mod.pak", "1159180273"];
    let result = publisher(&base, &server, &key, dir.path(), &mods).send_now().await;
    assert!(result.success() && result.status_code == 200, "the push is accepted: {result:?}");

    let read = shown(&base, &server).await;
    let modlist: Vec<&str> = read["Modlist"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(modlist, ["2886779102", "880454836", "1159180273"], "{read}");
    assert_eq!(read["ClientConnections"][0]["IpAddress"], "54.38.92.192", "shown like a sync list");
    assert_eq!(read["ClientConnections"][0]["Port"], 7777);
    assert_eq!(read["Status"]["State"], "Online");
    assert_eq!(read["Stale"], false);
    assert!(!read.to_string().contains("passwd"), "no password without the option");

    let wrong = "W".repeat(43);
    let result = publisher(&base, &server, &wrong, dir.path(), &mods).send_now().await;
    assert_eq!(result.outcome, ModApiPushOutcome::Unauthorized, "a wrong key is refused");

    let result = publisher(&base, &server, &key, dir.path(), &[r"C:\MyMods\Local.pak", "2886779102"]).send_now().await;
    assert!(result.success(), "a local pak alone is no reason to refuse: {result:?}");
    let read = shown(&base, &server).await;
    assert_eq!(read["Modlist"].as_array().unwrap().len(), 1, "{read}");
    assert!(!read.to_string().contains("MyMods"));
}
