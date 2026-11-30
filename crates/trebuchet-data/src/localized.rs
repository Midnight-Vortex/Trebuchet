//! Default texts that follow the UI language (port of `Trebuchet/Services/LocalizedDefaults.cs`).
//!
//! Notification templates and player messages ship with a default text per UI language. A value that is still one
//! of the known defaults (in any language) follows the current language; texts the user wrote, and empty texts, are
//! kept.

use crate::config::Config;
use crate::dotnet::TimeSpan;
use crate::server_profile::{RestartWarning, ServerProfile};
use crate::texts::{self, Text};

/// A language of the user interface (`AppConstants.UICultureList`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiLanguage {
    /// "en", the neutral resources.
    #[default]
    English,
    /// "fr".
    French,
    /// "de".
    German,
}

impl UiLanguage {
    /// Every UI language in the order of `AppConstants.UICultureList`.
    pub const ALL: [UiLanguage; 3] = [UiLanguage::English, UiLanguage::French, UiLanguage::German];

    /// The language of a culture name as the .NET resource lookup falls back: "de", "de-AT" are German, "fr-*"
    /// French, everything else (empty included) English.
    pub fn from_culture(culture: &str) -> UiLanguage {
        let language = culture.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
        match language.as_str() {
            "de" => UiLanguage::German,
            "fr" => UiLanguage::French,
            _ => UiLanguage::English,
        }
    }

    /// The culture code ("en", "fr", "de").
    pub fn code(self) -> &'static str {
        match self {
            UiLanguage::English => "en",
            UiLanguage::French => "fr",
            UiLanguage::German => "de",
        }
    }
}

/// `LocalizedDefaults.IsKnownDefault`: not empty, and the library default or the text of the key in a UI language.
fn is_known_default(text: &Text, value: &str, library_default: &str) -> bool {
    if value.is_empty() {
        // Empty is a deliberate choice ("no message" / "use the shared template"), never replaced.
        return false;
    }
    value == library_default || text.all().contains(&value)
}

/// `LocalizedDefaults.Localize`: switches a known default to the language; true when it changed.
fn localize(text: &Text, library_default: &str, value: &mut String, language: UiLanguage) -> bool {
    if !is_known_default(text, value, library_default) {
        return false;
    }
    let localized = text.get(language);
    if value == localized {
        return false;
    }
    *value = localized.to_string();
    true
}

/// The notification templates of [`Config`] with their resource text and library default
/// (`LocalizedDefaults.ConfigTemplates`).
pub fn config_templates(config: &mut Config) -> [(&'static Text, &'static str, &mut String); 15] {
    [
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_CRASH,
            Config::NOTIFICATION_SERVER_CRASH_DEFAULT,
            &mut config.notification_server_crash,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_ONLINE,
            Config::NOTIFICATION_SERVER_ONLINE_DEFAULT,
            &mut config.notification_server_online,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_STOP,
            Config::NOTIFICATION_SERVER_STOP_DEFAULT,
            &mut config.notification_server_stop,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_MANUAL_STOP,
            Config::NOTIFICATION_SERVER_MANUAL_STOP_DEFAULT,
            &mut config.notification_server_manual_stop,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_MANUAL_RESTART,
            Config::NOTIFICATION_SERVER_MANUAL_RESTART_DEFAULT,
            &mut config.notification_server_manual_restart,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_AUTOMATED_RESTART,
            Config::NOTIFICATION_SERVER_AUTOMATED_RESTART_DEFAULT,
            &mut config.notification_server_automated_restart,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_MOD_UPDATE,
            Config::NOTIFICATION_SERVER_MOD_UPDATE_DEFAULT,
            &mut config.notification_server_mod_update,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_SERVER_SERVER_UPDATE,
            Config::NOTIFICATION_SERVER_SERVER_UPDATE_DEFAULT,
            &mut config.notification_server_server_update,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_EXTERNAL_IP_CHANGED,
            Config::NOTIFICATION_EXTERNAL_IP_CHANGED_DEFAULT,
            &mut config.notification_external_ip_changed,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_CRASH_LOOP,
            Config::NOTIFICATION_CRASH_LOOP_DEFAULT,
            &mut config.notification_crash_loop,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_MOD_UPDATE_DETECTED,
            Config::NOTIFICATION_MOD_UPDATE_DETECTED_DEFAULT,
            &mut config.notification_mod_update_detected,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_TIMED_RESTART,
            Config::NOTIFICATION_TIMED_RESTART_DEFAULT,
            &mut config.notification_timed_restart,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_TIMED_STOP,
            Config::NOTIFICATION_TIMED_STOP_DEFAULT,
            &mut config.notification_timed_stop,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_COUNTDOWN_CANCELLED,
            Config::NOTIFICATION_COUNTDOWN_CANCELLED_DEFAULT,
            &mut config.notification_countdown_cancelled,
        ),
        (
            &texts::DEFAULT_NOTIFICATION_RESTART_POSTPONED,
            Config::NOTIFICATION_RESTART_POSTPONED_DEFAULT,
            &mut config.notification_restart_postponed,
        ),
    ]
}

/// Port of `LocalizedDefaults.LocalizeConfig`: switches every notification template that is still a known default to
/// `language`. Returns true when one changed (the settings need saving).
pub fn localize_config(config: &mut Config, language: UiLanguage) -> bool {
    let mut changed = false;
    for (text, library_default, value) in config_templates(config) {
        changed |= localize(text, library_default, value, language);
    }
    changed
}

const RESTART_WARNING_TEXTS: [&Text; 3] =
    [&texts::DEFAULT_RESTART_WARNING1, &texts::DEFAULT_RESTART_WARNING2, &texts::DEFAULT_RESTART_WARNING3];

/// Port of `LocalizedDefaults.RestartedMessage`.
pub fn restarted_message(language: UiLanguage) -> &'static str {
    texts::DEFAULT_MESSAGE_RESTARTED.get(language)
}

/// Port of `LocalizedDefaults.RestartWarnings`: the default warnings (5, 3, 1 minute) in `language`.
pub fn restart_warnings(language: UiLanguage) -> Vec<RestartWarning> {
    [5, 3, 1]
        .into_iter()
        .zip(RESTART_WARNING_TEXTS)
        .map(|(minutes, text)| RestartWarning::new(TimeSpan::from_minutes(minutes), text.get(language)))
        .collect()
}

/// Port of `LocalizedDefaults.LocalizeProfile`: switches the restart message and every restart warning that is still
/// one of the default texts to `language`. Returns true when one changed.
pub fn localize_profile(profile: &mut ServerProfile, language: UiLanguage) -> bool {
    let mut changed = localize(
        &texts::DEFAULT_MESSAGE_RESTARTED,
        ServerProfile::MESSAGE_RESTARTED_DEFAULT,
        &mut profile.message_restarted,
        language,
    );
    for warning in &mut profile.restart_warnings {
        for (text, library_default) in RESTART_WARNING_TEXTS.iter().zip(ServerProfile::RESTART_WARNING_MESSAGES_DEFAULT)
        {
            if localize(text, library_default, &mut warning.message, language) {
                changed = true;
                break;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_defaults_follow_the_language() {
        // ModListDisplayChecks: "Default notification texts follow the UI language, custom and empty texts stay".
        let mut config = Config {
            notification_server_online: "Mein eigener Text".into(),
            notification_server_stop: String::new(),
            ..Config::default()
        };
        assert!(localize_config(&mut config, UiLanguage::German));
        assert_eq!(config.notification_server_crash, "Server {serverName} ist abgestürzt");
        assert!(config.notification_mod_update_detected.starts_with("Mod-Updates gefunden: {modList}"));
        assert!(config.notification_timed_restart.contains("{minutes} Min. neu"));
        assert!(config.notification_timed_stop.contains("{minutes} Min. heruntergefahren"));
        assert!(config.notification_countdown_cancelled.contains("fällt aus"));
        assert_eq!(config.notification_server_online, "Mein eigener Text");
        assert_eq!(config.notification_server_stop, "");
        assert!(!localize_config(&mut config, UiLanguage::German), "nothing left to change");
        assert!(localize_config(&mut config, UiLanguage::English));
        assert_eq!(config.notification_server_crash, Config::NOTIFICATION_SERVER_CRASH_DEFAULT);
        assert!(!localize_config(&mut config, UiLanguage::French), "French has no texts of its own: English stays");

        let mut profile = ServerProfile::default();
        assert!(localize_profile(&mut profile, UiLanguage::German));
        assert!(profile.message_restarted.starts_with("Der Server wird neu gestartet"));
        assert!(profile.restart_warnings[0].message.starts_with("Der Server startet in 5 Minuten"));
        assert!(profile.restart_warnings[2].message.starts_with("NOCH EINE MINUTE"));
        profile.restart_warnings[1].message = "eigene Warnung".into();
        assert!(localize_profile(&mut profile, UiLanguage::English));
        assert_eq!(profile.restart_warnings[0].message, ServerProfile::RESTART_WARNING_MESSAGES_DEFAULT[0]);
        assert_eq!(profile.restart_warnings[1].message, "eigene Warnung");
    }

    #[test]
    fn defaults_in_a_language() {
        assert_eq!(restarted_message(UiLanguage::English), ServerProfile::MESSAGE_RESTARTED_DEFAULT);
        let warnings = restart_warnings(UiLanguage::German);
        assert_eq!(warnings.len(), 3);
        assert_eq!(warnings[1].before, TimeSpan::from_minutes(3));
        assert!(warnings[1].message.starts_with("Noch 3 Minuten"));
        assert_eq!(restart_warnings(UiLanguage::English), ServerProfile::restart_warnings_default());
    }

    #[test]
    fn languages() {
        assert_eq!(UiLanguage::from_culture("de-AT"), UiLanguage::German);
        assert_eq!(UiLanguage::from_culture("fr"), UiLanguage::French);
        assert_eq!(UiLanguage::from_culture(""), UiLanguage::English);
        assert_eq!(UiLanguage::from_culture("es"), UiLanguage::English);
        assert_eq!(UiLanguage::German.code(), "de");
    }
}
