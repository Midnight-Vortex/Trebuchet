//! Server info read back from the INI files of an instance, to attach to a server that already runs after a restart
//! of Trebuchet (port of `YuuIniServerFiles.GetInfosFromIni`, used by `Launcher.FindExistingServers`).

use crate::client::read_document;
use crate::document::IniDocument;
use crate::error::IniError;
use crate::server::server_ini_path;
use std::path::Path;

/// Title used when Engine.ini has no `ServerName` (the C# default, typo included).
pub const DEFAULT_TITLE: &str = "Conan Exile Dedicated Server";
/// Game port used when Engine.ini has no valid `[URL] Port`.
pub const DEFAULT_PORT: i32 = 7777;
/// Query port used when Engine.ini has no valid `[OnlineSubsystemSteam] GameServerQueryPort`.
pub const DEFAULT_QUERY_PORT: i32 = 27015;
/// RCon port used when RCon is enabled but Game.ini has no valid `RconPort`.
pub const DEFAULT_RCON_PORT: i32 = 25575;

/// What the launcher needs to watch a running server (the fields of `ConanServerInfos`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerInfos {
    /// Number of the instance (`Instance_N`).
    pub instance: i32,
    /// `[URL] Port`.
    pub port: i32,
    /// `[OnlineSubsystemSteam] GameServerQueryPort`. Not range-checked: the watcher tolerates invalid ports.
    pub query_port: i32,
    /// `[RconPlugin] RconPassword`.
    pub rcon_password: String,
    /// `[RconPlugin] RconPort` when `RconEnabled` is true, else 0 (no RCon).
    pub rcon_port: i32,
    /// `[OnlineSubsystem] ServerName`.
    pub title: String,
}

impl ServerInfos {
    /// Reads the values out of parsed Engine.ini and Game.ini. Only the first section of each name counts and in it
    /// the last occurrence of a key, as `GetSection` and `GetValue` do; unparsable numbers and bools give the defaults.
    pub fn from_documents(instance: i32, engine: &IniDocument, game: &IniDocument) -> Self {
        let engine_value = |section: &str, key: &str| engine.section(section).and_then(|s| s.value(key));
        let int = |document: &IniDocument, section: &str, key: &str, default: i32| {
            document.section(section).map_or(default, |s| s.int_or(key, default))
        };
        let rcon = game.section("RconPlugin");
        let rcon_enabled = rcon.is_some_and(|s| s.bool_or("RconEnabled", false));
        Self {
            instance,
            title: engine_value("OnlineSubsystem", "ServerName").unwrap_or(DEFAULT_TITLE).to_string(),
            port: int(engine, "URL", "Port", DEFAULT_PORT),
            query_port: int(engine, "OnlineSubsystemSteam", "GameServerQueryPort", DEFAULT_QUERY_PORT),
            rcon_password: rcon.and_then(|s| s.value("RconPassword")).unwrap_or_default().to_string(),
            rcon_port: if rcon_enabled { int(game, "RconPlugin", "RconPort", DEFAULT_RCON_PORT) } else { 0 },
        }
    }
}

/// Reads the server info of an instance from `<saved>\Config\WindowsServer\Engine.ini` and `Game.ini`
/// (`YuuIniServerFiles.GetInfosFromIni`). `saved_folder` is the physical folder behind `Instance_N\ConanSandbox\Saved`
/// (junction chain resolved by the OS layer). Missing files give the defaults; empty section names (`[]`) are
/// tolerated; a file that does not parse is an error (the launcher retries with its next scan).
pub fn read_server_infos(instance: i32, saved_folder: &Path) -> Result<ServerInfos, IniError> {
    let engine = read_document(&server_ini_path(saved_folder, "Engine"))?;
    let game = read_document(&server_ini_path(saved_folder, "Game"))?;
    Ok(ServerInfos::from_documents(instance, &engine, &game))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(saved: &Path, name: &str, content: &str) {
        let path = server_ini_path(saved, name);
        fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        fs::write(path, content).expect("write");
    }

    /// CrashDataChecks.RunningServerInfosReadEmptySections.
    #[test]
    fn empty_section_names_do_not_stop_the_attach() {
        let root = tempfile::tempdir().expect("temp dir");
        write(
            root.path(),
            "Engine",
            "[]\nStray=1\n[URL]\nPort=7790\n[OnlineSubsystem]\nServerName=Crash Check\n\
             [OnlineSubsystemSteam]\nGameServerQueryPort=27100\n",
        );
        write(
            root.path(),
            "Game",
            "[RconPlugin]\nRconEnabled=True\nRconPort=25600\nRconPassword=secret\n[]\nStray=2\n",
        );
        let infos = read_server_infos(0, root.path()).expect("attach");
        assert_eq!(infos.port, 7790);
        assert_eq!(infos.query_port, 27100);
        assert_eq!(infos.title, "Crash Check");
        assert_eq!(infos.rcon_port, 25600);
        assert_eq!(infos.rcon_password, "secret");
        assert_eq!(infos.instance, 0);
    }

    /// CrashLauncherChecks: a query port out of range is read, the watcher copes with it.
    #[test]
    fn out_of_range_query_port_is_read() {
        let root = tempfile::tempdir().expect("temp dir");
        write(root.path(), "Engine", "[OnlineSubsystemSteam]\nGameServerQueryPort=270150\n");
        let infos = read_server_infos(3, root.path()).expect("attach");
        assert_eq!(infos.query_port, 270_150);
        assert_eq!(infos.port, DEFAULT_PORT);
        assert_eq!(infos.title, DEFAULT_TITLE);
        assert_eq!((infos.rcon_port, infos.rcon_password.as_str()), (0, ""));
        assert_eq!(infos.instance, 3);
    }

    #[test]
    fn missing_files_give_defaults() {
        let root = tempfile::tempdir().expect("temp dir");
        let infos = read_server_infos(1, root.path()).expect("defaults");
        assert_eq!(
            infos,
            ServerInfos {
                instance: 1,
                port: 7777,
                query_port: 27015,
                rcon_password: String::new(),
                rcon_port: 0,
                title: "Conan Exile Dedicated Server".into()
            }
        );
    }

    #[test]
    fn rcon_and_first_section_rules() {
        let engine = IniDocument::parse("[URL]\nPort=abc\n[URL]\nPort=7790\n").expect("engine");
        let game = IniDocument::parse("[RconPlugin]\nRconEnabled=true\nRconPort=x\n").expect("game");
        let infos = ServerInfos::from_documents(0, &engine, &game);
        assert_eq!(infos.port, DEFAULT_PORT, "only the first [URL] counts, and its value is no number");
        assert_eq!(infos.rcon_port, DEFAULT_RCON_PORT, "RCon on with an invalid port: the default port");

        let off = IniDocument::parse("[RconPlugin]\nRconEnabled=1\nRconPort=25600\n").expect("game");
        assert_eq!(ServerInfos::from_documents(0, &engine, &off).rcon_port, 0, "1 is no .NET bool");
    }

    #[test]
    fn unparsable_file_is_an_error() {
        let root = tempfile::tempdir().expect("temp dir");
        write(root.path(), "Game", "[RconPlugin]\nbroken line\n");
        assert!(matches!(read_server_infos(0, root.path()), Err(IniError::Parse { .. })));
    }
}
