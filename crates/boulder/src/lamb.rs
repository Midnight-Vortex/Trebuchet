//! `boulder lamb client|server` and `boulder kill server|client` (port of `Boulder/Commands/*`): start the game or a
//! server instance the way Trebuchet does and exit, or find and kill the process.

use std::sync::Arc;
use std::time::Duration;
use trebuchet_core::GameEdition;
use trebuchet_data::Config;
use trebuchet_data::files::{AppFiles, AppPaths, app_config_dir, config_path};
use trebuchet_launcher::{
    LauncherDeps, LauncherHandle, LauncherOptions, LauncherThread, SettingsStore, spawn_launcher,
};

/// The settings, folders and a launcher (without its tick) of one edition.
pub struct Session {
    pub config: Config,
    pub paths: AppPaths,
    pub files: AppFiles,
    thread: Option<LauncherThread>,
}

impl Session {
    /// Reads the settings of `edition`; `None` (after telling why) when the saves are not available.
    pub fn open(edition: GameEdition) -> Result<Self, String> {
        let path = config_path(&app_config_dir(), edition);
        let config: Config = trebuchet_data::json::load_file(&path).map_err(|e| e.to_string())?;
        let paths = AppPaths::from_config(&config, edition);
        if !paths.is_profile_root_available() {
            return Err(
                trebuchet_i18n::Lang::En.tf("ProfileDirectoryMissing", &[&config.profile_directory, &path.display()])
            );
        }
        let files = AppFiles::new(&paths);
        Ok(Self { config, paths, files, thread: None })
    }

    /// Starts the launcher on `config` (kept in memory: Boulder does not change the settings file).
    fn launcher(&mut self, edition: GameEdition, experiment: bool, config: Config) -> Result<LauncherHandle, String> {
        let (thread, _) = start_launcher(edition, &self.paths, SettingsStore::new(config), experiment)?;
        let handle = thread.handle.clone();
        self.thread = Some(thread);
        Ok(handle)
    }
}

/// The Steam service of the data folder (download settings as the window has them) and a launcher without its own
/// tick on `settings`.
pub fn start_launcher(
    edition: GameEdition,
    paths: &AppPaths,
    settings: SettingsStore,
    experiment: bool,
) -> Result<(LauncherThread, SettingsStore), String> {
    let config = settings.get();
    let backend =
        trebuchet_data::json::load_file::<trebuchet_steam::BackendSettings>(&app_config_dir().join("downloads.json"))
            .unwrap_or_default();
    let steam_settings = trebuchet_steam::SteamSettings {
        backend: trebuchet_steam::BackendSettings {
            max_downloads: config.max_downloads.clamp(1, 16) as usize,
            ..backend
        },
        verify_all: config.verify_all,
    };
    let steam = trebuchet_steam::Steam::with_steamroom(
        paths.data_root(),
        edition,
        steam_settings,
        Arc::new(trebuchet_launcher::system::OsInstanceFs),
    )?;
    let mut options = LauncherOptions::new(edition);
    options.experiment = experiment;
    let deps = LauncherDeps::system(settings.clone(), options, Arc::new(steam));
    let thread = spawn_launcher(deps, false).map_err(|e| e.to_string())?;
    Ok((thread, settings))
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.shutdown();
        }
    }
}

/// `LambClientCommand`: the game with the save, the mod list (names as seen in Trebuchet; the default ones when not
/// given), BattlEye and the connection to join; then Boulder exits.
pub async fn lamb_client(
    edition: GameEdition,
    experiment: bool,
    save: &str,
    modlist: &str,
    battle_eye: bool,
    auto_connect: Option<String>,
) -> i32 {
    tracing::info!(profile = save, modlist, battle_eye, "Starting process");
    let result = async {
        let mut session = Session::open(edition)?;
        let mut config = session.config.clone();
        let save = session.files.client.resolve(save).map_err(|e| e.to_string())?;
        let list = session.files.resolve_mod_list(modlist).map_err(|e| e.to_string())?;
        config.selected_client_profile = session.files.client.reference(&save).uri();
        config.selected_client_modlist = list.uri();
        let connection = match auto_connect {
            Some(text) => Some(
                trebuchet_data::files::parse_client_connection_ref(&text)
                    .map(|(source, name)| trebuchet_data::files::connection_uri(&source, &name))
                    .ok_or_else(|| format!("{text} is not a client connection"))?,
            ),
            None => None,
        };
        let handle = session.launcher(edition, experiment, config)?;
        let process = handle.catapult_client_process(battle_eye, connection).await.map_err(|e| e.to_string())?;
        Ok::<_, String>(process)
    }
    .await;
    match result {
        Ok(process) => {
            tracing::info!("Process Started: {}", process.pid);
            0
        }
        Err(e) => {
            tracing::error!("Failed to start process: {e}");
            1
        }
    }
}

/// `LambServerCommand`: the server instance with the save and the mod list; refused when the instance runs already.
/// The pre-launch update of the launcher runs first.
pub async fn lamb_server(edition: GameEdition, experiment: bool, save: &str, modlist: &str, instance: i32) -> i32 {
    tracing::info!(profile = save, modlist, instance, "Starting process");
    let result = async {
        let mut session = Session::open(edition)?;
        let mut config = session.config.clone();
        if instance < 0 || instance >= config.server_instance_count {
            return Err(format!("Server instance {instance} does not exist"));
        }
        let save = session.files.server.resolve(save).map_err(|e| e.to_string())?;
        let list = session.files.resolve_mod_list(modlist).map_err(|e| e.to_string())?;
        config.set_instance_parameters(instance as usize, &list.uri(), &session.files.server.reference(&save).uri());
        let handle = session.launcher(edition, experiment, config)?;
        // The running servers must be known: their files are not updated and their saves are locked.
        handle.attach_running_servers().await.map_err(|e| e.to_string())?;
        if handle.active_servers().await.map_err(|e| e.to_string())?.contains(&instance) {
            return Err(format!("Server instance {instance} is already running"));
        }
        handle.catapult_server_process(instance).await.map_err(|e| e.to_string())
    }
    .await;
    match result {
        Ok(process) => {
            tracing::info!("Process Started: {}", process.pid);
            0
        }
        Err(e) => {
            tracing::error!("Failed to start process: {e}");
            1
        }
    }
}

/// `KillServerCommand`: finds the process of the instance and kills it.
pub async fn kill_server(edition: GameEdition, instance: i32) -> i32 {
    tracing::info!("Searching for process...");
    let result = async {
        let mut session = Session::open(edition)?;
        let config = session.config.clone();
        let handle = session.launcher(edition, false, config)?;
        let found = handle.find_server_processes().await.map_err(|e| e.to_string())?;
        let Some(server) = found.into_iter().find(|x| x.instance == instance) else {
            tracing::info!("Did not find process for instance {instance}");
            return Ok(());
        };
        tracing::info!("Found process: {} ({})", server.process.pid, server.process.name);
        kill_and_wait(server.process.pid).await
    }
    .await;
    finish_kill(result)
}

/// `KillClientCommand`: finds the game and kills it.
pub async fn kill_client(edition: GameEdition) -> i32 {
    tracing::info!("Searching for process...");
    let result = async {
        let mut session = Session::open(edition)?;
        let config = session.config.clone();
        let handle = session.launcher(edition, false, config)?;
        let Some(process) = handle.find_client_process().await.map_err(|e| e.to_string())? else {
            tracing::info!("Did not find the client process");
            return Ok(());
        };
        tracing::info!("Found process: {} ({})", process.pid, process.name);
        kill_and_wait(process.pid).await
    }
    .await;
    finish_kill(result)
}

async fn kill_and_wait(pid: u32) -> Result<(), String> {
    trebuchet_os::process::kill_process(pid).map_err(|e| e.to_string())?;
    // `WaitForExitAsync`: at most a minute.
    for _ in 0..600 {
        if !trebuchet_os::process::is_pid_alive(pid) {
            tracing::info!("Killed");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("process {pid} did not end"))
}

fn finish_kill(result: Result<(), String>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!("Failed to kill process: {e}");
            1
        }
    }
}
