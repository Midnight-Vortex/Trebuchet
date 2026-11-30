//! `LauncherModApiSource`: the mod list and the save of an instance, resolved exactly like the dashboard and the start
//! do it (`ResolveModList(Config.GetInstanceModlist(i))`), from the settings the launcher uses.

use crate::payload::ModApiServerInfo;
use crate::publisher::ModApiSource;
use async_trait::async_trait;
use std::sync::Arc;
use trebuchet_core::GameEdition;
use trebuchet_data::files::{AppFiles, AppPaths};
use trebuchet_data::{Config, ServerProfile};

/// Reads an instance from the settings `config` gives (the launcher's, so both always agree).
pub struct ConfigSource {
    config: Arc<dyn Fn() -> Config + Send + Sync>,
    edition: GameEdition,
}

impl ConfigSource {
    pub fn new(config: Arc<dyn Fn() -> Config + Send + Sync>, edition: GameEdition) -> Self {
        Self { config, edition }
    }
}

#[async_trait]
impl ModApiSource for ConfigSource {
    async fn server_info(&self, instance: i32) -> Option<ModApiServerInfo> {
        let (config, edition) = ((self.config)(), self.edition);
        tokio::task::spawn_blocking(move || read_instance(&config, edition, instance)).await.ok().flatten()
    }
}

/// What instance `instance` runs; `None` when it does not exist.
pub fn read_instance(config: &Config, edition: GameEdition, instance: i32) -> Option<ModApiServerInfo> {
    if instance < 0 || instance >= config.server_instance_count {
        return None;
    }
    let index = instance as usize;
    let files = AppFiles::new(&AppPaths::from_config(config, edition));
    let mod_list = files
        .resolve_mod_list(config.instance_modlist(index))
        .ok()
        .and_then(|reference| files.mod_list_entries(&reference))
        .unwrap_or_default();
    let profile = files
        .server
        .resolve_reference(config.instance_profile(index))
        .ok()
        .and_then(|name| files.server.load(&name).ok());
    Some(ModApiServerInfo {
        mod_list,
        server_name: profile.as_ref().map(|p| p.server_name.clone()).unwrap_or_default(),
        port: profile.as_ref().map_or(ServerProfile::GAME_CLIENT_PORT_DEFAULT, |p| p.game_client_port),
        password: profile.map(|p| p.server_password).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_is_read_from_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config {
            server_instance_count: 1,
            data_directory: dir.path().join("data").display().to_string(),
            profile_directory: dir.path().join("saves").display().to_string(),
            ..Config::default()
        };
        let files = AppFiles::new(&AppPaths::from_config(&config, GameEdition::Enhanced));
        let save = ServerProfile {
            server_name: "Schatten und Licht".into(),
            game_client_port: 7790,
            server_password: "geheim".into(),
            ..ServerProfile::default()
        };
        files.server.save("Main", &save).unwrap();
        let info = read_instance(&config, GameEdition::Enhanced, 0).unwrap();
        assert_eq!((info.server_name.as_str(), info.port), ("Schatten und Licht", 7790), "the save of the instance");
        assert_eq!(info.password, "geheim");
        assert!(read_instance(&config, GameEdition::Enhanced, 1).is_none(), "no such instance");
        assert!(read_instance(&config, GameEdition::Enhanced, -1).is_none());
    }
}
