//! The settings of the Mod API push (`ModApiConfig`): one file per game edition next to `settings.<edition>.json`,
//! `modapi.<edition>.json`. It holds no secret: the key lives in its own protected file next to it (`.key`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use trebuchet_core::GameEdition;
use trebuchet_data::json::null_as_default;

/// The server ID when none is set.
pub const DEFAULT_SERVER_ID: &str = "default";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModApiConfig {
    /// Push automatically (at start, on changes and every minute). Off until someone switches it on.
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    /// The address of `push.php`, https only (http only for this computer, for tests).
    #[serde(rename = "PushUrl", deserialize_with = "null_as_default")]
    pub push_url: String,
    /// The server instance (0 based) whose mod list and state are sent.
    #[serde(rename = "Instance")]
    pub instance: i32,
    /// The ID of the server on the API (its key in `config.php`).
    #[serde(rename = "ServerId", deserialize_with = "null_as_default")]
    pub server_id: String,
    /// The address players connect to (IP or host name). Empty: the external IP of this computer.
    #[serde(rename = "PublicAddress", deserialize_with = "null_as_default")]
    pub public_address: String,
    /// Send the server password with the connection. Off by default: the API is public.
    #[serde(rename = "SendPassword")]
    pub send_password: bool,
}

impl Default for ModApiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            push_url: String::new(),
            instance: 0,
            server_id: DEFAULT_SERVER_ID.into(),
            public_address: String::new(),
            send_password: false,
        }
    }
}

impl ModApiConfig {
    /// The values as the C# setters keep them: trimmed, an empty server ID is the default one.
    pub fn normalized(&self) -> Self {
        let server_id = self.server_id.trim();
        Self {
            push_url: self.push_url.trim().to_string(),
            server_id: if server_id.is_empty() { DEFAULT_SERVER_ID.into() } else { server_id.to_string() },
            public_address: self.public_address.trim().to_string(),
            ..self.clone()
        }
    }

    /// Reads the settings; a missing file gives the defaults, a damaged one the last good version (as every settings
    /// file of Trebuchet).
    pub fn load(path: &Path) -> Result<Self, trebuchet_data::json::JsonFileError> {
        trebuchet_data::json::load_file::<Self>(path).map(|c| c.normalized())
    }

    pub fn save(&self, path: &Path) -> Result<(), trebuchet_data::json::JsonFileError> {
        trebuchet_data::json::save_file(path, &self.normalized())
    }
}

/// `GetPath`: `modapi.<edition>.json` in the settings folder (`legacy`, `enhanced`, `enhancedptc`, the names of the
/// C# enum).
pub fn config_path(config_dir: &Path, edition: GameEdition) -> PathBuf {
    let name = match edition {
        GameEdition::Legacy => "legacy",
        GameEdition::Enhanced => "enhanced",
        GameEdition::EnhancedPtc => "enhancedptc",
    };
    config_dir.join(format!("modapi.{name}.json"))
}

/// `GetKeyPath`: the key next to the settings.
pub fn key_path(config_path: &Path) -> PathBuf {
    config_path.with_extension("key")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_and_format_follow_the_csharp_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = config_path(dir.path(), GameEdition::EnhancedPtc);
        assert!(path.ends_with("modapi.enhancedptc.json"));
        assert!(key_path(&path).ends_with("modapi.enhancedptc.key"));
        assert_eq!(ModApiConfig::load(&path).unwrap(), ModApiConfig::default(), "no file: defaults, push off");

        std::fs::write(
            &path,
            r#"{"Enabled":true,"PushUrl":null,"Instance":2,"ServerId":"  ","PublicAddress":" x.org "}"#,
        )
        .unwrap();
        let read = ModApiConfig::load(&path).unwrap();
        assert!(read.enabled && read.push_url.is_empty() && read.instance == 2 && !read.send_password);
        assert_eq!(read.server_id, DEFAULT_SERVER_ID, "an empty ID is the default one, null is nothing");
        assert_eq!(read.public_address, "x.org");

        let config = ModApiConfig { push_url: " https://a.org/push.php ".into(), server_id: "sul".into(), ..read };
        config.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("\"PushUrl\": \"https://a.org/push.php\"") && text.contains("\"ServerId\": \"sul\""),
            "{text}"
        );
    }
}
