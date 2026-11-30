//! The Mod API without the window: `boulder bot` pushes like the window does, and `boulder modapi` shows the
//! settings, sends once (a test of the settings and the key) or saves the key from the standard input.

use std::io::BufRead;
use std::sync::Arc;
use trebuchet_core::GameEdition;
use trebuchet_launcher::{LauncherBotActions, SettingsStore};
use trebuchet_modapi::publisher::{ModApiTiming, PublisherParts};
use trebuchet_modapi::{ConfigSource, HttpTransport, ModApiConfig, ModApiKeyStore, ModApiPublisher, ModApiPushResult};

/// The settings and the key of the edition; `None` (after telling why) when the settings can not be read.
fn load(edition: GameEdition) -> Option<(ModApiConfig, ModApiKeyStore)> {
    let path = trebuchet_modapi::config::config_path(&trebuchet_data::files::app_config_dir(), edition);
    let keys = ModApiKeyStore::new(trebuchet_modapi::config::key_path(&path));
    match ModApiConfig::load(&path) {
        Ok(config) => Some((config, keys)),
        Err(e) => {
            tracing::error!("The Mod API settings {} could not be read, the push stays off: {e}", path.display());
            None
        }
    }
}

/// A publisher on the launcher bridge (not started).
pub fn publisher(
    edition: GameEdition,
    bridge: Arc<LauncherBotActions>,
    settings: SettingsStore,
) -> Option<Arc<ModApiPublisher>> {
    let (config, keys) = load(edition)?;
    let transport = match HttpTransport::new() {
        Ok(transport) => Arc::new(transport),
        Err(e) => {
            tracing::error!("The Mod API could not be started: {e}");
            return None;
        }
    };
    Some(ModApiPublisher::new(PublisherParts {
        config,
        keys,
        actions: bridge.clone(),
        mod_updates: Some(bridge),
        source: Arc::new(ConfigSource::new(Arc::new(move || settings.get()), edition)),
        transport,
        external_ip: None,
        timing: ModApiTiming::default(),
    }))
}

/// One line for the console: the outcome and its detail, never the key.
fn describe(result: &ModApiPushResult) -> String {
    let mut text = format!("{:?}", result.outcome);
    if result.status_code != 0 {
        text.push_str(&format!(" ({})", result.status_code));
    }
    if !result.detail.is_empty() {
        text.push_str(&format!(": {}", trebuchet_discord::token::redactor::redact_str(&result.detail)));
    }
    text
}

/// `boulder modapi status`: the settings (the key only as set or not).
pub fn status(edition: GameEdition) -> i32 {
    let Some((config, keys)) = load(edition) else { return 1 };
    let url = trebuchet_modapi::rules::validate_push_url(&config.push_url)
        .map_or_else(|e| format!("{:?}", e), |u| trebuchet_modapi::rules::for_log(&u));
    tracing::info!("Enabled: {}", config.enabled);
    tracing::info!("Push address: {url}");
    tracing::info!("Server ID: {}", config.server_id);
    tracing::info!("Instance: {}", config.instance);
    let address = if config.public_address.is_empty() { "(external IP)" } else { &config.public_address };
    tracing::info!("Public address: {address}");
    tracing::info!("Send password: {}", config.send_password);
    tracing::info!("Key: {}", if keys.has_key() { "set" } else { "not set" });
    0
}

/// `boulder modapi set-key`: one line from the standard input (so the key is in no command line or history).
pub fn set_key(edition: GameEdition) -> i32 {
    let Some((_, keys)) = load(edition) else { return 1 };
    let mut line = String::new();
    if let Err(e) = std::io::stdin().lock().read_line(&mut line) {
        tracing::error!("Could not read the key: {e}");
        return 1;
    }
    match keys.save(&line) {
        Ok(()) => {
            tracing::info!("Mod API key saved");
            0
        }
        Err(e) => {
            tracing::error!("The key was not saved: {e}");
            1
        }
    }
}

/// `boulder modapi send`: the launcher looks at the running servers, then one push with the saved settings, also
/// when automatic sending is off. Exit code 0 when the API took it.
pub async fn send(edition: GameEdition, experiment: bool) -> i32 {
    let session = match crate::lamb::Session::open(edition) {
        Ok(session) => session,
        Err(e) => {
            tracing::error!("{e}");
            return 1;
        }
    };
    let config_path = trebuchet_data::files::config_path(&trebuchet_data::files::app_config_dir(), edition);
    let store = SettingsStore::with_path(session.config.clone(), config_path);
    let (thread, store) = match crate::lamb::start_launcher(edition, &session.paths, store, experiment) {
        Ok(started) => started,
        Err(e) => {
            tracing::error!("The launcher could not start: {e}");
            return 1;
        }
    };
    let runtime = tokio::runtime::Handle::current();
    let bridge = LauncherBotActions::new(thread.handle.clone(), store.clone(), edition, &runtime);
    if let Err(e) = thread.handle.attach_running_servers().await {
        tracing::warn!("The running servers could not be looked at: {e}");
    }
    let code = match publisher(edition, bridge, store) {
        Some(publisher) => {
            let result = publisher.send_now().await;
            if result.success() {
                tracing::info!("Sent: {}", describe(&result));
                0
            } else {
                tracing::error!("Not sent: {}", describe(&result));
                1
            }
        }
        None => 1,
    };
    thread.shutdown();
    code
}
