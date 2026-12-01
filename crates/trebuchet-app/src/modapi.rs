//! The Mod API in the window (`App.ConfigureModApi`, `SettingsPanel.BuildModApiFields`): the publisher starts with the
//! launcher and uses its bridge for the Discord bot (it works whether the bot runs or not); the card in the settings
//! edits `modapi.<edition>.json`, saves the key protected and sends by hand.

use crate::app::AppState;
use crate::fields::{self, Field};
use crate::i18n::{Lang, LangExt};
use crate::theme::Palette;
use crate::widgets::{self, Kind, Tone};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use trebuchet_core::GameEdition;
use trebuchet_modapi::key_store::KeySaveError;
use trebuchet_modapi::publisher::{ModApiTiming, PublisherParts};
use trebuchet_modapi::{
    ConfigSource, HttpTransport, ModApiConfig, ModApiKeyStore, ModApiPublisher, ModApiPushOutcome, ModApiPushResult,
};

/// What the window keeps of the Mod API.
#[derive(Default)]
pub struct ModApiView {
    /// What the card edits (the publisher gets a copy on every change).
    config: ModApiConfig,
    /// Where it is saved; `None`: sample data, nothing is saved.
    path: Option<PathBuf>,
    keys: Option<ModApiKeyStore>,
    publisher: Option<Arc<ModApiPublisher>>,
    key_input: String,
    key_message: Option<(Tone, &'static str)>,
    sending: Arc<AtomicBool>,
}

impl ModApiView {
    /// Reads the settings of the edition. Unreadable settings never stop Trebuchet: the push then stays off, and
    /// should anything save the defaults, they go next to the real file, never over it.
    pub fn load(config_dir: Option<PathBuf>, edition: GameEdition) -> Self {
        let Some(dir) = config_dir else { return Self::default() };
        let path = trebuchet_modapi::config::config_path(&dir, edition);
        let keys = ModApiKeyStore::new(trebuchet_modapi::config::key_path(&path));
        let (config, path) = match ModApiConfig::load(&path) {
            Ok(config) => (config, path),
            Err(e) => {
                tracing::error!("The Mod API settings {} could not be read, the push stays off: {e}", path.display());
                let mut aside = path.into_os_string();
                aside.push(".unreadable");
                (ModApiConfig::default(), PathBuf::from(aside))
            }
        };
        Self { config, path: Some(path), keys: Some(keys), ..Self::default() }
    }

    /// Starts the publisher once the launcher runs.
    pub fn start(
        &mut self,
        bridge: Arc<trebuchet_launcher::LauncherBotActions>,
        settings: trebuchet_launcher::SettingsStore,
        edition: GameEdition,
        rt: &tokio::runtime::Handle,
    ) {
        let (Some(keys), None) = (self.keys.clone(), &self.publisher) else { return };
        let transport = match HttpTransport::new() {
            Ok(transport) => Arc::new(transport),
            Err(e) => {
                tracing::error!("The Mod API could not be started: {e}");
                return;
            }
        };
        let publisher = ModApiPublisher::new(PublisherParts {
            config: self.config.clone(),
            keys,
            actions: bridge.clone(),
            mod_updates: Some(bridge),
            source: Arc::new(ConfigSource::new(Arc::new(move || settings.get()), edition)),
            transport,
            external_ip: None,
            timing: ModApiTiming::default(),
        });
        publisher.start(rt);
        self.publisher = Some(publisher);
    }

    /// Stops the push (a request under way is cancelled).
    pub fn shutdown(&self) {
        if let Some(publisher) = &self.publisher {
            publisher.shutdown();
        }
    }

    /// Saves at once and tells the publisher (`OnModApiChanged`). The fields keep what is typed (an emptied server ID
    /// stays empty while a new one is typed); only the saved and sent copy is trimmed and filled in.
    fn changed(&mut self) {
        let config = self.config.normalized();
        if let Some(path) = &self.path
            && let Err(e) = config.save(path)
        {
            tracing::error!("The Mod API settings could not be saved: {e}");
        }
        if let Some(publisher) = &self.publisher {
            publisher.settings_changed(config);
        }
    }
}

/// `ModApiResultText`.
pub fn result_text(l: Lang, result: &ModApiPushResult) -> String {
    use ModApiPushOutcome as O;
    match result.outcome {
        O::Sent => l.tf("ModApiResultSent", &[&result.status_code]),
        O::NotConfigured => l.tr("ModApiResultNotConfigured").into(),
        O::InvalidUrl => l.tr("ModApiResultInvalidUrl").into(),
        O::InvalidServerId => l.tr("ModApiResultInvalidServerId").into(),
        O::InvalidInstance => l.tr("ModApiResultInvalidInstance").into(),
        O::NoKey => l.tr("ModApiResultNoKey").into(),
        O::LauncherUnavailable => l.tr("ModApiResultLauncherUnavailable").into(),
        O::Unauthorized => l.tf("ModApiResultUnauthorized", &[&result.status_code]),
        O::Rejected => l.tf("ModApiResultRejected", &[&result.detail]),
        O::TooLarge => l.tr("ModApiResultTooLarge").into(),
        O::Redirected => l.tf("ModApiResultRedirected", &[&result.status_code]),
        O::ServerError => l.tf("ModApiResultServerError", &[&result.status_code]),
        O::Unreachable => l.tf("ModApiResultUnreachable", &[&result.detail]),
        O::Disabled => l.t("Automatisches Senden ist aus.", "Automatic sending is off.").into(),
        O::Cancelled => l.tr("ModApiResultCancelled").into(),
    }
}

fn f(l: Lang, title: &'static str, text: &'static str) -> Field<'static> {
    Field::new(l.tr(title)).text(l.tr(text))
}

/// The card of the settings (`BuildModApiFields`): every change is saved at once and sent soon after.
pub fn card(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let mut remove_key = false;
    let mut send_now = false;
    let view = &mut s.modapi;
    fields::section(ui, icon::CLOUD_ARROW_UP, Tone::Purple, l.tr("CatModApi"), |ui| {
        let mut changed = false;
        let d = ModApiConfig::default();
        let c = &mut view.config;
        changed |=
            fields::toggle(ui, l, f(l, "SettingModApiEnabled", "SettingModApiEnabledText"), &mut c.enabled, false);
        changed |=
            fields::text(ui, l, f(l, "SettingModApiUrl", "SettingModApiUrlText"), &mut c.push_url, &d.push_url, false);

        let has_key = view.keys.as_ref().is_some_and(ModApiKeyStore::has_key);
        let key_field = f(l, "SettingModApiKey", "SettingModApiKeyText").enabled(view.keys.is_some());
        if let Some(entered) = fields::secret(ui, l, key_field, has_key, &mut view.key_input)
            && let Some(keys) = &view.keys
        {
            view.key_message = Some(match keys.save(&entered) {
                Ok(()) => {
                    tracing::info!("Mod API key saved");
                    changed = true;
                    (Tone::Success, "SettingModApiKeySaved")
                }
                Err(KeySaveError::Invalid) => (Tone::Danger, "SettingModApiKeyInvalid"),
                Err(KeySaveError::Unsupported) => (Tone::Warning, "SettingModApiKeyNeedsWindows"),
                Err(KeySaveError::Io(e)) => {
                    tracing::error!("The Mod API key could not be saved: {e}");
                    (Tone::Danger, "SettingModApiKeySaveFailed")
                }
            });
        }
        if has_key || view.key_message.is_some() {
            ui.horizontal(|ui| {
                if let Some((tone, key)) = view.key_message {
                    widgets::pill(ui, tone, l.tr(key), false);
                }
                if has_key
                    && widgets::button(ui, Kind::Ghost, Some(icon::TRASH), l.tr("SettingModApiKeyRemoveTitle"))
                        .clicked()
                {
                    remove_key = true;
                }
            });
        }

        let mut instance = i64::from(c.instance);
        if fields::int(ui, l, f(l, "SettingModApiInstance", "SettingModApiInstanceText"), &mut instance, 0, 99, 0) {
            c.instance = instance.clamp(0, 99) as i32;
            changed = true;
        }
        changed |= fields::text(
            ui,
            l,
            f(l, "SettingModApiServerId", "SettingModApiServerIdText"),
            &mut c.server_id,
            &d.server_id,
            false,
        );
        changed |= fields::text(
            ui,
            l,
            f(l, "SettingModApiAddress", "SettingModApiAddressText"),
            &mut c.public_address,
            &d.public_address,
            false,
        );
        changed |= fields::toggle(
            ui,
            l,
            f(l, "SettingModApiSendPassword", "SettingModApiSendPasswordText"),
            &mut c.send_password,
            false,
        );

        let sending = view.sending.load(Ordering::SeqCst);
        let last = view.publisher.as_ref().and_then(|p| p.last_result());
        let send_field = f(l, "SettingModApiSendNow", "SettingModApiSendNowText").enabled(view.publisher.is_some());
        let (_, _) = fields::custom(ui, l, send_field, true, |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    send_now = widgets::button_enabled(
                        ui,
                        Kind::Secondary,
                        Some(icon::CLOUD_ARROW_UP),
                        l.tr("SettingModApiSendNow"),
                        !sending,
                    )
                    .clicked();
                    if sending {
                        widgets::spinner(ui, 16.0, Palette::current(ui.ctx()).text_muted);
                    }
                });
                if let Some((result, at)) = &last {
                    let tone = if result.success() {
                        Tone::Success
                    } else if result.outcome.is_failure() {
                        Tone::Danger
                    } else {
                        Tone::Neutral
                    };
                    let time = at.with_timezone(&chrono::Local).format("%H:%M:%S");
                    ui.horizontal_wrapped(|ui| {
                        widgets::pill(ui, tone, &result_text(l, result), false);
                        ui.label(RichText::new(time.to_string()).color(p.text_faint));
                    });
                } else if view.publisher.is_none() {
                    ui.label(
                        RichText::new(l.t(
                            "Sendet, sobald der Launcher läuft (nicht mit Beispieldaten).",
                            "Sends once the launcher runs (not with sample data).",
                        ))
                        .color(p.text_muted),
                    );
                }
            });
            false
        });
        if changed {
            view.changed();
        }
    });
    if send_now && let Some(publisher) = s.modapi.publisher.clone() {
        let sending = s.modapi.sending.clone();
        sending.store(true, Ordering::SeqCst);
        s.spawn(move |_, _| async move {
            publisher.send_now().await;
            sending.store(false, Ordering::SeqCst);
        });
    }
    if remove_key && let Some(keys) = s.modapi.keys.clone() {
        s.spawn(move |dialogs, _| async move {
            if !dialogs
                .confirm_danger(
                    l.tr("SettingModApiKeyRemoveTitle"),
                    l.tr("SettingModApiKeyRemoveText"),
                    l.tr("SettingModApiKeyRemoveTitle"),
                )
                .await
            {
                return;
            }
            match keys.delete() {
                Ok(()) => tracing::info!("Mod API key removed"),
                Err(e) => tracing::error!("The Mod API key could not be removed: {e}"),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_the_api_as_text() {
        let sent = ModApiPushResult { outcome: ModApiPushOutcome::Sent, status_code: 200, detail: String::new() };
        assert_eq!(result_text(Lang::En, &sent), "Sent, the API answered 200.");
        let refused = ModApiPushResult {
            outcome: ModApiPushOutcome::Rejected,
            status_code: 400,
            detail: "invalid modlist entry".into(),
        };
        assert_eq!(result_text(Lang::En, &refused), "Refused (400): invalid modlist entry");
    }
}
